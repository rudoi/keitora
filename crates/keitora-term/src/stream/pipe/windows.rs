//! The Windows transport: an overlapped named pipe client. Reads go through
//! tokio, driven by one small current-thread runtime on its own thread; writes
//! are this crate's own overlapped writes (`write`), so a failed write is
//! reported for the frame it wrote, never for the next one.
//!
//! The runtime thread only drives the I/O and timer drivers. `read` runs on the
//! caller's thread: first without waiting (the pipe's own buffer often has the
//! bytes), and only when that would block through `Handle::block_on`. Writes
//! run on the caller's thread too, so the reader thread can wait in a read while
//! the writer thread writes: the handle is overlapped, so neither waits on the
//! other.

mod write;

use std::io;
use std::os::windows::io::AsRawHandle;
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use tokio::net::windows::named_pipe::{ClientOptions, NamedPipeClient};
use tokio::runtime::Handle;
use tokio::sync::{oneshot, watch};

use super::pipe_name;
use crate::stream::lock;
pub(super) use write::Started;
use write::Writer;

/// The runtime thread. It ends when the last port or link holding it is gone.
struct Runtime {
    handle: Handle,
    /// Dropping it ends the runtime thread.
    _stop: oneshot::Sender<()>,
}

impl Runtime {
    fn start() -> io::Result<Arc<Self>> {
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_io()
            .enable_time()
            .build()?;
        let handle = rt.handle().clone();
        let (stop, stopped) = oneshot::channel::<()>();
        std::thread::Builder::new()
            .name("keitora-term-pipe".to_owned())
            .spawn(move || {
                rt.block_on(async {
                    let _ = stopped.await;
                });
            })?;
        Ok(Arc::new(Self {
            handle,
            _stop: stop,
        }))
    }
}

/// Opens pipe connections; starts the runtime thread on first use.
#[derive(Default)]
pub(super) struct Connector {
    runtime: Mutex<Option<Arc<Runtime>>>,
}

impl Connector {
    fn runtime(&self) -> io::Result<Arc<Runtime>> {
        let mut slot = lock(&self.runtime);
        if let Some(rt) = &*slot {
            return Ok(rt.clone());
        }
        let rt = Runtime::start()?;
        *slot = Some(rt.clone());
        Ok(rt)
    }

    pub(super) fn connect(&self, path: &Path) -> io::Result<Conn> {
        let rt = self.runtime()?;
        let pipe = {
            let _ctx = rt.handle.enter();
            ClientOptions::new().open(pipe_name(path))?
        };
        let writer = Writer::new(pipe.as_raw_handle())?;
        let (closed, read_closed) = watch::channel(false);
        Ok(Conn {
            writer,
            pipe,
            closed,
            read_closed: Mutex::new(read_closed),
            rt,
        })
    }
}

/// One pipe connection. Field order matters: the writer (which waits for its
/// write in flight) is dropped while the pipe is open, and the pipe while the
/// runtime it is registered with still runs.
pub(super) struct Conn {
    writer: Writer,
    pipe: NamedPipeClient,
    closed: watch::Sender<bool>,
    /// The reads' one subscription to `closed` (only the reader thread reads,
    /// so the lock is never contended), instead of one per read.
    read_closed: Mutex<watch::Receiver<bool>>,
    rt: Arc<Runtime>,
}

fn closed_error() -> io::Error {
    io::Error::new(io::ErrorKind::ConnectionAborted, "link closed")
}

/// A pipe whose server end went away reads as the end of the stream.
fn is_disconnect(e: &io::Error) -> bool {
    matches!(
        e.kind(),
        io::ErrorKind::BrokenPipe | io::ErrorKind::NotConnected | io::ErrorKind::ConnectionReset
    )
}

impl Conn {
    /// Reads at least one byte; `Ok(0)` at the end of the stream, `TimedOut`
    /// after `timeout`, an error once [`Conn::close`] was called.
    pub(super) fn read(&self, buf: &mut [u8], timeout: Option<Duration>) -> io::Result<usize> {
        let mut closed = lock(&self.read_closed);
        if *closed.borrow() {
            return Err(closed_error());
        }
        let pipe = &self.pipe;
        // Bytes the pipe already holds are taken without a runtime hop.
        match pipe.try_read(buf) {
            Ok(n) => return Ok(n),
            Err(e) if e.kind() == io::ErrorKind::WouldBlock => {}
            Err(e) if is_disconnect(&e) => return Ok(0),
            Err(e) => return Err(e),
        }
        let closed = &mut *closed;
        // A blocked read waits on both the pipe and `close`: dropping the
        // handle from another thread is not possible while it is borrowed, and
        // cancelling the overlapped read would need unsafe Win32 calls.
        self.rt.handle.block_on(async move {
            let read = async {
                loop {
                    pipe.readable().await?;
                    match pipe.try_read(buf) {
                        Ok(n) => return Ok(n),
                        Err(e) if e.kind() == io::ErrorKind::WouldBlock => {}
                        Err(e) if is_disconnect(&e) => return Ok(0),
                        Err(e) => return Err(e),
                    }
                }
            };
            let bounded = async {
                match timeout {
                    Some(t) => tokio::time::timeout(t, read)
                        .await
                        .unwrap_or_else(|_| Err(io::ErrorKind::TimedOut.into())),
                    None => read.await,
                }
            };
            tokio::select! {
                biased;
                _ = closed.wait_for(|c| *c) => Err(closed_error()),
                r = bounded => r,
            }
        })
    }

    /// Writes one frame and waits for it to go out (after the write in flight
    /// before it, if any); fails once [`Conn::close`] was called.
    pub(super) fn write_all(&self, bytes: &[u8]) -> io::Result<()> {
        self.writer.write(bytes)
    }

    /// Starts writing one frame without waiting, on the calling thread (no
    /// runtime hop): `WouldBlock` while a write is still in flight.
    pub(super) fn try_write(&self, bytes: &[u8]) -> io::Result<Started> {
        self.writer.try_start(bytes)
    }

    /// Waits for the write in flight and reports how that frame's write ended.
    pub(super) fn flush(&self) -> io::Result<()> {
        self.writer.finish()
    }

    /// Wakes a blocked `read` and cancels a write in flight; later ones fail.
    /// The handle itself closes when the connection is dropped.
    pub(super) fn close(&self) {
        self.closed.send_replace(true);
        self.writer.close();
    }
}
