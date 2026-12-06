use std::sync::atomic::AtomicUsize;
use std::sync::mpsc;
use std::sync::Arc;
use std::thread::JoinHandle;

use super::*;
use crate::stream::wire;
use crate::stream::wire::codec::fixtures::*;
use crate::stream::{ByteStream, HistoryChunk, Out, Pump, Screen, Snapshot, StreamEvent, TrySend};

/// A socket path no other test uses. On Windows only its pipe name is used
/// (nothing is created on disk); on Unix it is a socket file under the temp dir.
fn unique_socket() -> PathBuf {
    static NEXT: AtomicUsize = AtomicUsize::new(0);
    let n = NEXT.fetch_add(1, Ordering::Relaxed);
    let name = format!("kst-{}-{n}", std::process::id());
    if cfg!(windows) {
        PathBuf::from(format!(r"D:\scratch\{name}\herdr-client.sock"))
    } else {
        std::env::temp_dir().join(format!("{name}.sock"))
    }
}

// ---- the loopback far end ------------------------------------------------------

#[cfg(windows)]
mod far {
    use std::path::Path;

    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::windows::named_pipe::{NamedPipeServer, ServerOptions};
    use tokio::runtime::Runtime;

    /// A listening pipe instance, before a client connects.
    pub struct Listener {
        rt: Runtime,
        pipe: NamedPipeServer,
    }

    /// A listening pipe; `in_buffer` sets its inbound buffer (what the client
    /// can write before the server reads).
    pub fn listen_with(path: &Path, in_buffer: Option<u32>) -> Listener {
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let pipe = {
            let _ctx = rt.enter();
            let mut opts = ServerOptions::new();
            opts.first_pipe_instance(true);
            if let Some(n) = in_buffer {
                opts.in_buffer_size(n);
            }
            opts.create(super::pipe_name(path)).unwrap()
        };
        Listener { rt, pipe }
    }

    impl Listener {
        pub fn accept(self) -> Peer {
            let Listener { rt, pipe } = self;
            rt.block_on(pipe.connect()).unwrap();
            Peer { rt, pipe }
        }
    }

    /// The server end of one connection.
    pub struct Peer {
        rt: Runtime,
        pipe: NamedPipeServer,
    }

    impl Peer {
        /// One frame's payload; `None` once the client is gone.
        pub fn read_frame(&mut self) -> Option<Vec<u8>> {
            let pipe = &mut self.pipe;
            self.rt.block_on(async move {
                let mut len = [0u8; 4];
                pipe.read_exact(&mut len).await.ok()?;
                let mut payload = vec![0u8; u32::from_le_bytes(len) as usize];
                pipe.read_exact(&mut payload).await.ok()?;
                Some(payload)
            })
        }

        pub fn write(&mut self, bytes: &[u8]) {
            let pipe = &mut self.pipe;
            let _ = self.rt.block_on(async move { pipe.write_all(bytes).await });
        }

        /// Breaks the connection from the server's side, unread bytes and all.
        pub fn hang_up(&mut self) {
            self.pipe.disconnect().unwrap();
        }
    }
}

#[cfg(unix)]
mod far {
    use std::io::{Read, Write};
    use std::os::unix::net::{UnixListener, UnixStream};
    use std::path::{Path, PathBuf};

    pub struct Listener {
        listener: UnixListener,
        path: PathBuf,
    }

    /// A listening socket (the buffer size is a Windows pipe setting).
    pub fn listen_with(path: &Path, _in_buffer: Option<u32>) -> Listener {
        let _ = std::fs::remove_file(path);
        Listener {
            listener: UnixListener::bind(path).unwrap(),
            path: path.to_path_buf(),
        }
    }

    impl Listener {
        pub fn accept(self) -> Peer {
            let (stream, _) = self.listener.accept().unwrap();
            let _ = std::fs::remove_file(&self.path);
            Peer { stream }
        }
    }

    pub struct Peer {
        stream: UnixStream,
    }

    impl Peer {
        pub fn read_frame(&mut self) -> Option<Vec<u8>> {
            let mut len = [0u8; 4];
            self.stream.read_exact(&mut len).ok()?;
            let mut payload = vec![0u8; u32::from_le_bytes(len) as usize];
            self.stream.read_exact(&mut payload).ok()?;
            Some(payload)
        }

        pub fn write(&mut self, bytes: &[u8]) {
            let _ = self.stream.write_all(bytes);
        }
    }
}

use far::Peer;

impl Peer {
    fn send_hex(&mut self, payload: &str) {
        self.write(&wire::codec::frame(&hex(payload)));
    }

    /// Reads until the client closes the connection.
    fn drain(&mut self) {
        while self.read_frame().is_some() {}
    }
}

/// Listens on a fresh socket and runs `script` on the first connection, on its
/// own thread. The listener exists before this returns.
fn serve(script: impl FnOnce(&mut Peer) + Send + 'static) -> (PathBuf, JoinHandle<()>) {
    serve_with(None, script)
}

/// As `serve`, with the pipe's inbound buffer set to `in_buffer` bytes on
/// Windows (a small one leaves a large unread frame's write in flight).
fn serve_with(
    in_buffer: Option<u32>,
    script: impl FnOnce(&mut Peer) + Send + 'static,
) -> (PathBuf, JoinHandle<()>) {
    let path = unique_socket();
    let listener = far::listen_with(&path, in_buffer);
    let handle = std::thread::spawn(move || {
        let mut peer = listener.accept();
        script(&mut peer);
    });
    (path, handle)
}

/// A small inbound buffer: a large frame the server does not read leaves the
/// client's write in flight.
#[cfg(windows)]
fn serve_small(script: impl FnOnce(&mut Peer) + Send + 'static) -> (PathBuf, JoinHandle<()>) {
    serve_with(Some(4096), script)
}

/// An input frame far larger than the small inbound buffer (and under the
/// frame cap), so its write cannot complete before the server reads.
#[cfg(windows)]
fn big_input() -> ClientMsg {
    ClientMsg::Input(vec![b'x'; 512 * 1024])
}

fn fast() -> Waits {
    Waits {
        welcome: Duration::from_millis(300),
        first: Duration::from_millis(300),
    }
}

fn pane() -> PaneId {
    PaneId("w1:p1".into())
}

fn open(port: &PipePort) -> Result<Box<dyn Link>, LinkError> {
    port.open(&pane(), Size::new(120, 40), 500)
}

/// The usual accepting server: welcome, then a Snapshot.
fn accept_hello(peer: &mut Peer) -> Vec<u8> {
    let hello = peer.read_frame().expect("hello");
    peer.send_hex(SERVER_WELCOME_STREAM);
    peer.send_hex(SERVER_SNAPSHOT);
    hello
}

// ---- pure rules ------------------------------------------------------------------

// The client socket is derived exactly as the server derives it, so the port
// connects where the server listens.
#[test]
fn derive_client_socket_inserts_client_before_sock() {
    assert_eq!(
        derive_client_socket(Path::new("D:/scratch/herdr.sock")),
        PathBuf::from("D:/scratch/herdr-client.sock")
    );
    assert_eq!(
        derive_client_socket(Path::new("/tmp/custom-api")),
        PathBuf::from("/tmp/custom-api-client.sock")
    );
    assert_eq!(
        derive_client_socket(Path::new("herdr.sock")),
        PathBuf::from("herdr-client.sock")
    );
    assert_eq!(
        derive_client_socket(Path::new("")),
        PathBuf::from("herdr-client.sock")
    );
}

// The pipe is the raw path string behind `\\.\pipe\`, separators and all: a
// forward-slash override derives a mixed-separator name on Windows.
#[test]
fn pipe_name_is_the_socket_path_string() {
    assert_eq!(
        pipe_name(Path::new(r"C:\Users\x\proj\herdr-client.sock")),
        r"\\.\pipe\C:\Users\x\proj\herdr-client.sock"
    );
    #[cfg(windows)]
    assert_eq!(
        pipe_name(&derive_client_socket(Path::new("D:/scratch/herdr.sock"))),
        r"\\.\pipe\D:/scratch\herdr-client.sock"
    );
}

// A frame is whole only once its payload is all there, and a declared length
// over the server's cap is refused before its payload is waited for.
#[test]
fn frame_len_waits_for_whole_frames_and_refuses_oversized_ones() {
    assert_eq!(frame_len(&[3, 0, 0]), Ok(None));
    assert_eq!(frame_len(&[3, 0, 0, 0, 1, 2]), Ok(None));
    assert_eq!(frame_len(&[3, 0, 0, 0, 1, 2, 3, 1, 0]), Ok(Some(3)));
    assert_eq!(frame_len(&[0, 0, 0, 0]), Ok(Some(0)));
    let at_cap = (MAX_FRAME_SIZE as u32).to_le_bytes();
    assert_eq!(frame_len(&at_cap), Ok(None));
    let over = ((MAX_FRAME_SIZE + 1) as u32).to_le_bytes();
    assert_eq!(frame_len(&over), Err(MAX_FRAME_SIZE + 1));
}

// The read buffer takes frames where they lie, moves the unread tail to the
// front only when it runs out of room, and grows to hold a frame whole.
#[test]
fn the_read_buffer_compacts_only_when_full_and_grows_for_big_frames() {
    let mut r = Reader {
        buf: vec![0; 8],
        start: 0,
        end: 0,
    };
    assert_eq!(r.room().len(), 8);
    r.buf[..6].copy_from_slice(&[1, 2, 3, 4, 5, 6]);
    r.end = 6;
    assert_eq!(r.room().len(), 2, "room behind the unread bytes");
    r.start = 4;
    r.end = 8;
    let room = r.room().len();
    assert_eq!((r.start, r.end, room), (0, 4, 4), "compacted when full");
    assert_eq!(&r.buf[..4], &[5, 6, 0, 0]);
    r.end = 8;
    assert!(
        r.room().len() >= READ_CHUNK - 8,
        "grown when full of one frame"
    );
    assert_eq!(&r.buf[..2], &[5, 6]);
}

// Many frames in one read and one frame over many reads (bigger than the read
// buffer) both come out whole and in order.
#[test]
fn frames_arrive_whole_however_the_reads_split_them() {
    let big: Vec<u8> = (0..(READ_CHUNK * 3 / 2)).map(|i| i as u8).collect();
    let (path, server) = serve(move |p| {
        accept_hello(p);
        // Three small frames in one write.
        let mut burst = Vec::new();
        for _ in 0..3 {
            burst.extend(wire::codec::frame(&hex(SERVER_EVENT_SCHEME_NONE)));
        }
        p.write(&burst);
        // One StreamBytes frame larger than the read buffer.
        let mut payload = vec![22, 0];
        payload.extend(varint_len(big.len()));
        payload.extend(&big);
        p.write(&wire::codec::frame(&payload));
        p.send_hex(SERVER_ENDED_4);
        p.drain();
    });
    let link = open(&PipePort::new(path)).unwrap();
    assert!(matches!(link.recv(), Ok(LinkMsg::Snapshot(_))));
    for _ in 0..3 {
        assert!(matches!(link.recv(), Ok(LinkMsg::Event { offset: 79, .. })));
    }
    match link.recv() {
        Ok(LinkMsg::Bytes { offset: 0, bytes }) => {
            assert_eq!(bytes.len(), READ_CHUNK * 3 / 2);
            assert!(bytes.iter().enumerate().all(|(i, b)| *b == i as u8));
        }
        other => panic!("{:?}", other.map(|_| ())),
    }
    assert_eq!(link.recv(), Ok(LinkMsg::Ended(WireEndReason::Detached)));
    link.close();
    drop(link);
    server.join().unwrap();
}

/// bincode's varint for a length: one byte under 251, else `0xfb` and a `u16`
/// or `0xfc` and a `u32`, little-endian.
fn varint_len(n: usize) -> Vec<u8> {
    match n {
        0..=250 => vec![n as u8],
        251..=0xffff => {
            let mut v = vec![0xfb];
            v.extend((n as u16).to_le_bytes());
            v
        }
        _ => {
            let mut v = vec![0xfc];
            v.extend((n as u32).to_le_bytes());
            v
        }
    }
}

// ---- open and the hello ----------------------------------------------------------

// The hello carries the pane, size, history window and takeover flag in the
// server's encoding, and the Snapshot read during open is the first recv.
#[test]
fn open_sends_the_hello_and_the_snapshot_is_the_first_recv() {
    let (tx, rx) = mpsc::channel();
    let (path, server) = serve(move |peer| {
        tx.send(accept_hello(peer)).unwrap();
        peer.send_hex(SERVER_BYTES);
        peer.drain();
    });
    let link = open(&PipePort::new(path)).expect("open");
    let hello = rx.recv().unwrap();
    let mut expect = hex(CLIENT_STREAM_HELLO);
    // The fixture hello carries 9x18 cell pixels; the port sends 0x0.
    let px = expect.len() - 5;
    expect[px] = 0;
    expect[px + 1] = 0;
    assert_eq!(hello, expect);
    match link.recv() {
        Ok(LinkMsg::Snapshot(s)) => assert_eq!(s.cols, 120),
        other => panic!("{other:?}"),
    }
    match link.recv() {
        Ok(LinkMsg::Bytes { offset, bytes }) => {
            assert_eq!(offset, u64::MAX - 3);
            assert_eq!(bytes.len(), 256);
        }
        other => panic!("{other:?}"),
    }
    link.close();
    drop(link);
    server.join().unwrap();
}

// Every way a server can turn the hello down maps to the LinkError the stream
// turns into the right end reason or retry.
#[test]
fn hello_rejections_map_to_link_errors() {
    type Script = fn(&mut Peer);
    let cases: Vec<(&str, Script, LinkError)> = vec![
        (
            "welcome with an error",
            |p| {
                p.read_frame();
                p.send_hex(SERVER_WELCOME_ERROR);
            },
            LinkError::Incompatible("client version 21 is older".into()),
        ),
        (
            "closed without a reply (a stock server)",
            |p| {
                p.read_frame();
            },
            LinkError::Incompatible(NO_REPLY.into()),
        ),
        (
            "no reply in time",
            |p| {
                p.read_frame();
                p.drain();
            },
            LinkError::Incompatible(NO_REPLY.into()),
        ),
        (
            "shutdown instead of a welcome",
            |p| {
                p.read_frame();
                p.send_hex(SERVER_SHUTDOWN_NONE);
            },
            LinkError::Incompatible(NO_REPLY.into()),
        ),
        (
            "pane not found after the welcome",
            |p| {
                p.read_frame();
                p.send_hex(SERVER_WELCOME_STREAM);
                p.send_hex(SERVER_ENDED_2);
            },
            LinkError::NotFound,
        ),
        (
            "another controller holds the pane",
            |p| {
                p.read_frame();
                p.send_hex(SERVER_WELCOME_STREAM);
                p.send_hex(SERVER_SHUTDOWN);
            },
            LinkError::Refused("terminal already has a controller; retry with takeover".into()),
        ),
        (
            "a bare shutdown after the welcome",
            |p| {
                p.read_frame();
                p.send_hex(SERVER_WELCOME_STREAM);
                p.send_hex(SERVER_SHUTDOWN_NONE);
            },
            LinkError::Refused("the server shut the connection after its welcome".into()),
        ),
    ];
    for (what, script, want) in cases {
        let (path, server) = serve(script);
        let got = open(&PipePort::new(path).with_waits(fast()));
        assert_eq!(got.err(), Some(want), "{what}");
        server.join().unwrap();
    }
}

// A welcome for another render encoding is not a stream server.
#[test]
fn a_welcome_for_another_encoding_is_incompatible() {
    let (path, server) = serve(|p| {
        p.read_frame();
        let mut welcome = hex(SERVER_WELCOME_STREAM);
        welcome[2] = 1; // TerminalAnsi
        p.write(&wire::codec::frame(&welcome));
    });
    match open(&PipePort::new(path).with_waits(fast())) {
        Err(LinkError::Incompatible(msg)) => assert!(msg.contains("TerminalAnsi"), "{msg}"),
        other => panic!("{:?}", other.err()),
    }
    server.join().unwrap();
}

// Without takeover the hello says so; a closed link after the welcome is a
// plain failed attempt (Io), not an end.
#[test]
fn takeover_flag_and_a_drop_after_the_welcome() {
    let (tx, rx) = mpsc::channel();
    let (path, server) = serve(move |p| {
        let hello = p.read_frame().unwrap();
        tx.send(hello).unwrap();
        p.send_hex(SERVER_WELCOME_STREAM);
    });
    let got = open(&PipePort::new(path).with_takeover(false).with_waits(fast()));
    assert!(matches!(got, Err(LinkError::Io(_))), "{:?}", got.err());
    let hello = rx.recv().unwrap();
    // tag, version, target ("w1:p1": length 5 then the bytes), then takeover.
    assert_eq!(&hello[..8], &[21, 22, 5, b'w', b'1', b':', b'p', b'1']);
    assert_eq!(hello[8], 0);
    server.join().unwrap();
}

// Nobody listening is a failed attempt, retried by the stream's budget.
#[test]
fn a_missing_socket_is_an_io_error() {
    let got = open(&PipePort::new(unique_socket()));
    assert!(matches!(got, Err(LinkError::Io(_))), "{:?}", got.err());
}

// ---- the link -------------------------------------------------------------------

// The Link contract: a reader blocked in recv on a quiet link never holds up
// a send. The server only answers once it has the input, so a send stalled
// behind the read would deadlock (and fail this test by timeout).
#[test]
fn a_blocked_recv_does_not_stall_send() {
    let (path, server) = serve(|p| {
        accept_hello(p);
        let input = p.read_frame().expect("input");
        assert_eq!(input, hex(CLIENT_INPUT));
        p.send_hex(SERVER_ENDED_1);
        p.drain();
    });
    let link: Arc<dyn Link> = Arc::from(open(&PipePort::new(path)).unwrap());
    assert!(matches!(link.recv(), Ok(LinkMsg::Snapshot(_))));
    let (tx, rx) = mpsc::channel();
    let reader = {
        let link = link.clone();
        std::thread::spawn(move || tx.send(link.recv()).unwrap())
    };
    // Let the reader block in its read first.
    std::thread::sleep(Duration::from_millis(50));
    let sent = Instant::now();
    link.send(ClientMsg::Input(b"ls\r\x1b[A".to_vec())).unwrap();
    let got = rx
        .recv_timeout(Duration::from_secs(5))
        .expect("send stalled behind the blocked recv");
    assert!(sent.elapsed() < Duration::from_secs(5));
    assert_eq!(got, Ok(LinkMsg::Ended(WireEndReason::PaneExited)));
    reader.join().unwrap();
    link.close();
    drop(link);
    server.join().unwrap();
}

// try_send writes a whole frame on the calling thread when the pipe takes it
// (on Unix it always hands the message back for the lane), and a closed link
// refuses it.
#[test]
fn try_send_writes_inline_or_hands_the_message_back() {
    let (tx, rx) = mpsc::channel();
    let (path, server) = serve(move |p| {
        accept_hello(p);
        tx.send(p.read_frame().expect("input")).unwrap();
        p.drain();
    });
    let link = open(&PipePort::new(path)).unwrap();
    assert!(matches!(link.recv(), Ok(LinkMsg::Snapshot(_))));
    let msg = ClientMsg::Input(b"ls\r\x1b[A".to_vec());
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        match link.try_send(msg.clone()) {
            TrySend::Sent => break,
            TrySend::Blocked(back) if cfg!(unix) => {
                assert_eq!(back, msg);
                link.send(back).unwrap();
                break;
            }
            TrySend::Blocked(back) => {
                assert_eq!(back, msg, "handed back untouched");
                assert!(Instant::now() < deadline, "the pipe never took it");
                std::thread::sleep(Duration::from_millis(1));
            }
            other => panic!("{other:?}"),
        }
    }
    assert_eq!(rx.recv().unwrap(), hex(CLIENT_INPUT));
    link.close();
    assert_eq!(
        link.try_send(ClientMsg::Detach),
        TrySend::Failed(ClientMsg::Detach, LinkError::Closed)
    );
    drop(link);
    server.join().unwrap();
}

// Two inputs typed back to back both go out inline: the second does not wait
// for the runtime thread to see the first one's completion.
#[cfg(windows)]
#[test]
fn back_to_back_inline_writes_are_both_sent() {
    let (tx, rx) = mpsc::channel();
    let (path, server) = serve(move |p| {
        accept_hello(p);
        tx.send((p.read_frame(), p.read_frame())).unwrap();
        p.drain();
    });
    let link = open(&PipePort::new(path)).unwrap();
    assert!(matches!(link.recv(), Ok(LinkMsg::Snapshot(_))));
    let msg = ClientMsg::Input(b"ls\r\x1b[A".to_vec());
    assert_eq!(link.try_send(msg.clone()), TrySend::Sent);
    assert_eq!(link.try_send(msg), TrySend::Sent);
    let (a, b) = rx.recv_timeout(Duration::from_secs(5)).unwrap();
    assert_eq!(a.as_deref(), Some(hex(CLIENT_INPUT).as_slice()));
    assert_eq!(b.as_deref(), Some(hex(CLIENT_INPUT).as_slice()));
    link.close();
    drop(link);
    server.join().unwrap();
}

// A frame whose write is still in flight when the server goes away fails its
// own flush, so that message (and no other) is the one given back; the next
// message fails on its own.
#[cfg(windows)]
#[test]
fn a_write_in_flight_when_the_link_breaks_fails_its_own_flush() {
    let (go_tx, go_rx) = mpsc::channel::<()>();
    let (path, server) = serve_small(move |p| {
        accept_hello(p);
        go_rx.recv().unwrap();
        p.hang_up();
    });
    let link = open(&PipePort::new(path)).unwrap();
    assert!(matches!(link.recv(), Ok(LinkMsg::Snapshot(_))));
    assert_eq!(link.try_send(big_input()), TrySend::InFlight(big_input()));
    // Nothing else goes out while it is in flight.
    let small = ClientMsg::Input(b"a".to_vec());
    assert_eq!(
        link.try_send(small.clone()),
        TrySend::Blocked(small.clone())
    );
    go_tx.send(()).unwrap();
    server.join().unwrap();
    assert!(
        link.flush().is_err(),
        "the in-flight write's failure is its own"
    );
    assert!(matches!(link.try_send(small.clone()), TrySend::Failed(m, _) if m == small));
}

// A frame in flight that the server then reads flushes fine: nothing comes back.
#[cfg(windows)]
#[test]
fn a_write_in_flight_that_the_server_reads_flushes_ok() {
    let (go_tx, go_rx) = mpsc::channel::<()>();
    let (got_tx, got_rx) = mpsc::channel();
    let (path, server) = serve_small(move |p| {
        accept_hello(p);
        go_rx.recv().unwrap();
        got_tx.send(p.read_frame()).unwrap();
        p.drain();
    });
    let link = open(&PipePort::new(path)).unwrap();
    assert!(matches!(link.recv(), Ok(LinkMsg::Snapshot(_))));
    assert_eq!(link.try_send(big_input()), TrySend::InFlight(big_input()));
    go_tx.send(()).unwrap();
    assert_eq!(link.flush(), Ok(()));
    let frame = got_rx
        .recv_timeout(Duration::from_secs(5))
        .unwrap()
        .unwrap();
    assert_eq!(frame, wire::codec::encode_client_frame(&big_input())[4..]);
    link.close();
    drop(link);
    server.join().unwrap();
}

// A link that breaks while idle fails only the next message: the earlier one,
// delivered, is not blamed.
#[cfg(windows)]
#[test]
fn an_idle_break_fails_only_the_next_message() {
    let (path, server) = serve(move |p| {
        accept_hello(p);
        assert_eq!(
            p.read_frame().as_deref(),
            Some(hex(CLIENT_INPUT).as_slice())
        );
        p.hang_up();
    });
    let link = open(&PipePort::new(path)).unwrap();
    assert!(matches!(link.recv(), Ok(LinkMsg::Snapshot(_))));
    link.send(ClientMsg::Input(b"ls\r\x1b[A".to_vec())).unwrap();
    server.join().unwrap();
    let next = ClientMsg::Input(b"b".to_vec());
    assert!(matches!(link.try_send(next.clone()), TrySend::Failed(m, _) if m == next));
    assert_eq!(link.flush(), Ok(()), "nothing else is owed");
}

// close() wakes a flush waiting on a write the server never reads.
#[cfg(windows)]
#[test]
fn close_wakes_a_flush_waiting_on_a_write_in_flight() {
    let (done_tx, done_rx) = mpsc::channel::<()>();
    let (path, server) = serve_small(move |p| {
        accept_hello(p);
        let _ = done_rx.recv();
    });
    let link: Arc<dyn Link> = Arc::from(open(&PipePort::new(path)).unwrap());
    assert!(matches!(link.recv(), Ok(LinkMsg::Snapshot(_))));
    assert_eq!(link.try_send(big_input()), TrySend::InFlight(big_input()));
    let (tx, rx) = mpsc::channel();
    let flusher = {
        let link = link.clone();
        std::thread::spawn(move || tx.send(link.flush()).unwrap())
    };
    std::thread::sleep(Duration::from_millis(50));
    assert!(
        rx.try_recv().is_err(),
        "the flush waits while the write is in flight"
    );
    link.close();
    let got = rx
        .recv_timeout(Duration::from_secs(2))
        .expect("close did not wake the flush");
    assert!(got.is_err());
    flusher.join().unwrap();
    drop(link);
    done_tx.send(()).unwrap();
    server.join().unwrap();
}

// Dropping a link with a write in flight cancels it and returns.
#[cfg(windows)]
#[test]
fn dropping_a_link_with_a_write_in_flight_returns() {
    let (done_tx, done_rx) = mpsc::channel::<()>();
    let (path, server) = serve_small(move |p| {
        accept_hello(p);
        let _ = done_rx.recv();
    });
    let link = open(&PipePort::new(path)).unwrap();
    assert!(matches!(link.recv(), Ok(LinkMsg::Snapshot(_))));
    assert_eq!(link.try_send(big_input()), TrySend::InFlight(big_input()));
    let started = Instant::now();
    drop(link);
    assert!(started.elapsed() < Duration::from_secs(2));
    done_tx.send(()).unwrap();
    server.join().unwrap();
}

// close() wakes a recv blocked on a quiet link with Closed; later calls fail.
#[test]
fn close_unblocks_a_blocked_recv() {
    let (path, server) = serve(|p| {
        accept_hello(p);
        p.drain();
    });
    let link: Arc<dyn Link> = Arc::from(open(&PipePort::new(path)).unwrap());
    assert!(matches!(link.recv(), Ok(LinkMsg::Snapshot(_))));
    let (tx, rx) = mpsc::channel();
    let reader = {
        let link = link.clone();
        std::thread::spawn(move || tx.send(link.recv()).unwrap())
    };
    std::thread::sleep(Duration::from_millis(50));
    link.close();
    let got = rx
        .recv_timeout(Duration::from_secs(5))
        .expect("close did not wake recv");
    assert_eq!(got, Err(LinkError::Closed));
    reader.join().unwrap();
    assert_eq!(link.recv(), Err(LinkError::Closed));
    assert_eq!(link.send(ClientMsg::Detach), Err(LinkError::Closed));
    link.close();
    drop(link);
    server.join().unwrap();
}

// A frame over the 2 MiB cap ends the link instead of being buffered; the
// server going away reads as Closed.
#[test]
fn an_oversized_frame_or_a_vanished_server_ends_the_link() {
    let (path, server) = serve(|p| {
        accept_hello(p);
        p.write(&((MAX_FRAME_SIZE + 1) as u32).to_le_bytes());
        p.drain();
    });
    let link = open(&PipePort::new(path)).unwrap();
    assert!(matches!(link.recv(), Ok(LinkMsg::Snapshot(_))));
    match link.recv() {
        Err(LinkError::Io(msg)) => assert!(msg.contains("exceeds"), "{msg}"),
        other => panic!("{other:?}"),
    }
    link.close();
    drop(link);
    server.join().unwrap();

    let (path, server) = serve(|p| {
        accept_hello(p);
    });
    let link = open(&PipePort::new(path)).unwrap();
    assert!(matches!(link.recv(), Ok(LinkMsg::Snapshot(_))));
    server.join().unwrap();
    assert_eq!(link.recv(), Err(LinkError::Closed));
}

// Messages a stream connection has no use for are skipped, not surfaced.
#[test]
fn legacy_messages_are_skipped() {
    let (path, server) = serve(|p| {
        accept_hello(p);
        p.send_hex(SERVER_ENDPOINT_CONTROL);
        p.send_hex(SERVER_WELCOME_STREAM);
        p.send_hex(SERVER_ENDED_4);
        p.drain();
    });
    let link = open(&PipePort::new(path)).unwrap();
    assert!(matches!(link.recv(), Ok(LinkMsg::Snapshot(_))));
    assert_eq!(link.recv(), Ok(LinkMsg::Ended(WireEndReason::Detached)));
    link.close();
    drop(link);
    server.join().unwrap();
}

// ---- through a ByteStream ---------------------------------------------------------

#[derive(Default)]
struct Rec {
    resets: usize,
    fed: Vec<u8>,
}

impl Screen for Rec {
    fn reset(&mut self, _snapshot: &Snapshot) {
        self.resets += 1;
        self.fed.clear();
    }
    fn feed(&mut self, bytes: &[u8]) {
        self.fed.extend_from_slice(bytes);
    }
    fn event(&mut self, _event: &StreamEvent) {}
    fn history(&mut self, _chunk: &HistoryChunk) {}
}

// End to end over a real pipe: the stream resets from the Snapshot, feeds the
// bytes at its offset, sends input on the writer lane, and ends sticky.
#[test]
fn a_byte_stream_over_the_pipe_port() {
    let (path, server) = serve(|p| {
        p.read_frame().expect("hello");
        p.send_hex(SERVER_WELCOME_STREAM);
        // A Snapshot at offset 0 so the bytes below follow it exactly.
        let mut snap = hex(SERVER_SNAPSHOT);
        let offset_at = 1;
        assert_eq!(snap[offset_at], 0xfd, "u64 varint marker");
        snap.splice(offset_at..offset_at + 9, [0u8]);
        p.write(&wire::codec::frame(&snap));
        // Bytes at offset 0: tag 22, offset 0, length 2, "ok".
        p.write(&wire::codec::frame(&[22, 0, 2, b'o', b'k']));
        // The stream fills the Snapshot's history window on its own first.
        let input = loop {
            let frame = p.read_frame().expect("input");
            if frame[0] != 23 {
                break frame;
            }
        };
        assert_eq!(input, hex(CLIENT_INPUT));
        p.send_hex(SERVER_ENDED_1);
        p.drain();
    });
    let (wake_tx, wake_rx) = mpsc::channel::<()>();
    let wake_tx = Mutex::new(wake_tx);
    let mut stream = ByteStream::connect(
        Arc::new(PipePort::new(path)),
        pane(),
        Size::new(120, 40),
        0,
        Arc::new(move || {
            let _ = lock(&wake_tx).send(());
        }),
    );
    let mut screen = Rec::default();
    let deadline = Instant::now() + Duration::from_secs(5);
    let mut sent = false;
    let end = loop {
        assert!(Instant::now() < deadline, "stream stalled");
        match stream.pump(&mut screen) {
            Pump::Ended(reason) => break reason,
            Pump::Changed { more: true } => continue,
            _ => {}
        }
        if !sent && screen.fed == b"ok" {
            stream
                .send(Out::Input(b"ls\r\x1b[A".to_vec()))
                .expect("send");
            sent = true;
        }
        let _ = wake_rx.recv_timeout(Duration::from_millis(50));
    };
    assert_eq!(end, crate::stream::EndReason::PaneExited);
    assert_eq!(screen.resets, 1);
    assert_eq!(screen.fed, b"ok");
    assert_eq!(
        stream.send(Out::Input(vec![1])),
        Err(crate::stream::SendError::Ended)
    );
    drop(stream);
    server.join().unwrap();
}
