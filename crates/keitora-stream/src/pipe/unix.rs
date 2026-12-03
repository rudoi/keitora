//! The Unix transport: a blocking `UnixStream`. Reads and writes on one socket
//! do not wait on each other, and `shutdown` wakes a blocked read.

use std::io::{self, Read, Write};
use std::net::Shutdown;
use std::os::unix::net::UnixStream;
use std::path::Path;
use std::sync::Mutex;
use std::time::Duration;

/// Braced, not a unit struct: the port builds either platform's connector with `default()`.
#[derive(Default)]
pub(super) struct Connector {}

impl Connector {
    pub(super) fn connect(&self, path: &Path) -> io::Result<Conn> {
        Ok(Conn {
            stream: UnixStream::connect(path)?,
            writing: Mutex::new(()),
        })
    }
}

pub(super) struct Conn {
    stream: UnixStream,
    writing: Mutex<()>,
}

impl Conn {
    /// Reads at least one byte; `Ok(0)` at the end of the stream (or after
    /// [`Conn::close`]), `TimedOut` after `timeout`.
    pub(super) fn read(&self, buf: &mut [u8], timeout: Option<Duration>) -> io::Result<usize> {
        if let Some(t) = timeout {
            self.stream
                .set_read_timeout(Some(t.max(Duration::from_millis(1))))?;
        }
        let r = (&self.stream).read(buf);
        if timeout.is_some() {
            self.stream.set_read_timeout(None)?;
        }
        match r {
            Err(e) if e.kind() == io::ErrorKind::WouldBlock => Err(io::ErrorKind::TimedOut.into()),
            r => r,
        }
    }

    /// Writes one frame whole: frames from different threads never interleave.
    /// Inline writes are not used on Unix (the link keeps the trait's
    /// `try_send`): every message takes the writer lane, whose blocking write
    /// never waits on a blocked read here.
    pub(super) fn write_all(&self, bytes: &[u8]) -> io::Result<()> {
        let _whole = crate::lock(&self.writing);
        (&self.stream).write_all(bytes)
    }

    pub(super) fn close(&self) {
        let _ = self.stream.shutdown(Shutdown::Both);
    }
}
