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
            tolerate_peer_gone(
                self.stream
                    .set_read_timeout(Some(t.max(Duration::from_millis(1)))),
            )?;
        }
        let r = (&self.stream).read(buf);
        if timeout.is_some() {
            tolerate_peer_gone(self.stream.set_read_timeout(None))?;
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
        let _whole = crate::stream::lock(&self.writing);
        (&self.stream).write_all(bytes)
    }

    pub(super) fn close(&self) {
        let _ = self.stream.shutdown(Shutdown::Both);
    }
}

/// macOS refuses a socket option (`EINVAL`) once the peer has shut the connection. A read
/// can't block then, so it goes ahead without the timeout and still gets what the peer
/// sent before it went.
fn tolerate_peer_gone(set: io::Result<()>) -> io::Result<()> {
    match set {
        Err(e) if e.raw_os_error() == Some(EINVAL) => Ok(()),
        r => r,
    }
}

/// `EINVAL`, which is 22 on every Unix this builds for.
const EINVAL: i32 = 22;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_refused_option_after_the_peer_went_is_tolerated_and_others_are_not() {
        assert!(tolerate_peer_gone(Err(io::Error::from_raw_os_error(EINVAL))).is_ok());
        assert!(tolerate_peer_gone(Ok(())).is_ok());
        let other = tolerate_peer_gone(Err(io::Error::from_raw_os_error(9))).unwrap_err();
        assert_eq!(other.raw_os_error(), Some(9));
    }
}
