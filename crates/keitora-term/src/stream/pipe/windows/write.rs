//! The pipe's writes, issued by this module rather than through tokio, so every
//! write's result belongs to the frame it wrote.
//!
//! tokio's (mio's) pipe write copies the bytes, starts an overlapped write and
//! reports them taken; a write that fails later reports its error to the *next*
//! write, which can't tell it from its own. Here each frame is one overlapped
//! `WriteFile` with this module's own `OVERLAPPED`, and its result is read back
//! for that frame alone.
//!
//! Invariants the `unsafe` below relies on:
//!
//! - **No completion packet.** tokio associated the handle with its completion
//!   port, and mio takes every packet on that port for one of its own
//!   `OVERLAPPED` wrappers. A write whose `hEvent` has its low bit set queues no
//!   packet (documented for `GetQueuedCompletionStatus`), so the module's one
//!   `WriteFile` call, in [`Writer::start`], always sets the tagged event just
//!   before it.
//! - **Nothing moves or frees while a write is in flight.** The `OVERLAPPED` and
//!   the frame's bytes live in one boxed [`Slot`] that never moves; `in_flight`
//!   is set while the system may still use them, and only the holder of its
//!   lock, with it clear, writes to them. Drop cancels and waits for an
//!   in-flight write before anything is freed, while the pipe handle (owned by
//!   the connection, dropped after this) is still open.
//! - **Cancelling touches nothing.** `close` may run on another thread while a
//!   writer waits; it passes the `OVERLAPPED`'s address to `CancelIoEx` (which
//!   only compares it), never a reference to it.

use std::cell::UnsafeCell;
use std::io;
use std::mem::ManuallyDrop;
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle, RawHandle};
use std::ptr;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, TryLockError};

use windows_sys::Win32::Foundation::{
    ERROR_IO_PENDING, ERROR_NOT_FOUND, FALSE, HANDLE, TRUE, WAIT_OBJECT_0,
};
use windows_sys::Win32::Storage::FileSystem::WriteFile;
use windows_sys::Win32::System::Threading::{
    CreateEventW, ResetEvent, WaitForSingleObject, INFINITE,
};
use windows_sys::Win32::System::IO::{CancelIoEx, GetOverlappedResult, OVERLAPPED};

use super::closed_error;
use crate::stream::lock;

/// A frame buffer larger than this is let go once its write is done, so one big
/// paste doesn't hold its size for the link's life.
const KEEP_BUFFER: usize = 64 * 1024;

/// How long drop waits for a cancelled write to end before leaking its slot.
const DROP_WAIT_MS: u32 = 2000;

/// How an inline write went: [`Writer::try_start`] answers `WouldBlock` (or an
/// error) when it took nothing.
#[derive(Debug, PartialEq, Eq)]
pub(in crate::stream::pipe) enum Started {
    /// The whole frame is in the pipe.
    Done,
    /// The whole frame's write is in flight: [`Writer::finish`] waits for it
    /// and reports how it ended.
    InFlight,
}

/// What the system may use while a write is in flight. Boxed, so it never moves.
struct Slot {
    overlapped: UnsafeCell<OVERLAPPED>,
    /// The frame being written; the system reads it until the write completes.
    buf: UnsafeCell<Vec<u8>>,
    /// The manual-reset event the write signals.
    event: OwnedHandle,
}

impl Slot {
    fn event(&self) -> HANDLE {
        self.event.as_raw_handle() as HANDLE
    }
}

/// Issues the pipe's writes, one in flight at most.
pub(super) struct Writer {
    pipe: HANDLE,
    /// Dropped by hand: leaked instead if the system may still be using it.
    slot: ManuallyDrop<Box<Slot>>,
    /// A write was started and its result not yet read: the slot is the
    /// system's until then.
    in_flight: Mutex<bool>,
    /// Set by `close`; a write started after it is cancelled by its starter.
    closed: AtomicBool,
}

// SAFETY: the raw handles are plain kernel handles, usable from any thread; the
// slot's cells are written only under `in_flight`'s lock with no write in
// flight (see the module invariants), and `close` passes only the
// `OVERLAPPED`'s address.
unsafe impl Send for Writer {}
// SAFETY: as for `Send`.
unsafe impl Sync for Writer {}

impl Writer {
    /// A writer for `pipe`, an overlapped handle that outlives it.
    pub(super) fn new(pipe: RawHandle) -> io::Result<Self> {
        // SAFETY: plain call; a null name and null attributes are allowed.
        // Manual reset, as waiting on an `OVERLAPPED`'s event requires.
        let event = unsafe { CreateEventW(ptr::null(), TRUE, FALSE, ptr::null()) };
        if event.is_null() {
            return Err(io::Error::last_os_error());
        }
        Ok(Self {
            pipe: pipe as HANDLE,
            slot: ManuallyDrop::new(Box::new(Slot {
                // SAFETY: an all-zero `OVERLAPPED` is its documented initial state.
                overlapped: UnsafeCell::new(unsafe { std::mem::zeroed() }),
                buf: UnsafeCell::new(Vec::new()),
                // SAFETY: a new, valid event handle that nothing else owns.
                event: unsafe { OwnedHandle::from_raw_handle(event as RawHandle) },
            })),
            in_flight: Mutex::new(false),
            closed: AtomicBool::new(false),
        })
    }

    /// Starts writing `bytes` without waiting: `WouldBlock` while another write
    /// is in flight or a writer holds the lock.
    pub(super) fn try_start(&self, bytes: &[u8]) -> io::Result<Started> {
        let mut in_flight = match self.in_flight.try_lock() {
            Ok(guard) => guard,
            Err(TryLockError::Poisoned(p)) => p.into_inner(),
            Err(TryLockError::WouldBlock) => return Err(io::ErrorKind::WouldBlock.into()),
        };
        if *in_flight {
            return Err(io::ErrorKind::WouldBlock.into());
        }
        self.start(&mut in_flight, bytes)
    }

    /// Writes `bytes` and waits until the write ended. Fails unstarted while
    /// another frame's write is in flight: that one's result is `finish`'s to
    /// report (the link's contract has a flush claim it before anything else
    /// is sent), never this frame's.
    pub(super) fn write(&self, bytes: &[u8]) -> io::Result<()> {
        let mut in_flight = lock(&self.in_flight);
        if *in_flight {
            return Err(io::Error::other("another frame's write is still in flight"));
        }
        match self.start(&mut in_flight, bytes)? {
            Started::Done => Ok(()),
            Started::InFlight => self.wait(&mut in_flight),
        }
    }

    /// Waits for the write in flight and reports how it ended; `Ok` when none
    /// is.
    pub(super) fn finish(&self) -> io::Result<()> {
        let mut in_flight = lock(&self.in_flight);
        if *in_flight {
            self.wait(&mut in_flight)
        } else {
            Ok(())
        }
    }

    /// Cancels a write in flight (its waiter wakes with an error) and every
    /// later start.
    pub(super) fn close(&self) {
        self.closed.store(true, Ordering::SeqCst);
        self.cancel();
    }

    fn cancel(&self) {
        // SAFETY: the handle is open for the writer's life; the `OVERLAPPED`'s
        // address only identifies which of the handle's operations to cancel.
        // With no write of ours in flight this fails with `ERROR_NOT_FOUND`,
        // which is fine.
        unsafe { CancelIoEx(self.pipe, self.slot.overlapped.get()) };
    }

    /// Issues one `WriteFile` of `bytes` from the slot. Requires the lock with
    /// no write in flight.
    fn start(&self, in_flight: &mut bool, bytes: &[u8]) -> io::Result<Started> {
        debug_assert!(!*in_flight);
        if self.closed.load(Ordering::SeqCst) {
            return Err(closed_error());
        }
        let len = u32::try_from(bytes.len())
            .map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "frame too large"))?;
        let slot = &**self.slot;
        // SAFETY: no write is in flight (the caller holds the lock and it is
        // clear), so nothing else reads or writes the cells; the event is ours
        // and open.
        let ok = unsafe {
            let buf = &mut *slot.buf.get();
            buf.clear();
            buf.extend_from_slice(bytes);
            let ov = &mut *slot.overlapped.get();
            *ov = std::mem::zeroed();
            // The low bit keeps the completion off tokio's completion port.
            ov.hEvent = (slot.event() as usize | 1) as HANDLE;
            // `WriteFile` documents resetting the event itself; done here too,
            // so a stale signal can't end the wait whatever it does with the
            // tagged handle.
            ResetEvent(slot.event());
            // SAFETY (the call): `buf` and the `OVERLAPPED` stay put and unread
            // by us until the write completes (`in_flight` below).
            WriteFile(
                self.pipe,
                buf.as_ptr(),
                len,
                ptr::null_mut(),
                slot.overlapped.get(),
            )
        };
        if ok != 0 {
            // Done at once; its result is read like a completed one's.
            return self.result().map(|()| Started::Done);
        }
        let e = io::Error::last_os_error();
        if e.raw_os_error() != Some(ERROR_IO_PENDING as i32) {
            return Err(e);
        }
        *in_flight = true;
        // A `close` that ran before the write was issued cancelled nothing;
        // this sees its flag (both sides are SeqCst), so the write can't be
        // left waiting on a server that never reads.
        if self.closed.load(Ordering::SeqCst) {
            self.cancel();
        }
        Ok(Started::InFlight)
    }

    /// Waits for the write in flight to complete and reads its result.
    fn wait(&self, in_flight: &mut bool) -> io::Result<()> {
        debug_assert!(*in_flight);
        // A failed wait leaves the write the system's (still in flight, and
        // drop deals with it).
        self.wait_done()?;
        *in_flight = false;
        self.result()
    }

    /// Reads the result of the last write, which has completed.
    fn result(&self) -> io::Result<()> {
        let slot = &**self.slot;
        let mut written = 0u32;
        // SAFETY: the write was issued with this `OVERLAPPED` on this handle and
        // has completed (at once, or its event is signalled), so this only reads
        // its result.
        let ok =
            unsafe { GetOverlappedResult(self.pipe, slot.overlapped.get(), &mut written, FALSE) };
        if ok == 0 {
            return Err(io::Error::last_os_error());
        }
        // SAFETY: the write is done; the buffer is ours again.
        let buf = unsafe { &mut *slot.buf.get() };
        let len = buf.len();
        if buf.capacity() > KEEP_BUFFER {
            // A big paste's frame is not kept for the link's life.
            *buf = Vec::new();
        }
        if written as usize != len {
            // A byte-mode pipe write completes whole or fails; anything else
            // means the frame was cut.
            return Err(io::ErrorKind::WriteZero.into());
        }
        Ok(())
    }

    /// Blocks until the write in flight has completed (its event signalled).
    fn wait_done(&self) -> io::Result<()> {
        if self.wait_done_for(INFINITE) {
            Ok(())
        } else {
            Err(io::Error::last_os_error())
        }
    }

    /// Whether the write in flight completed within `ms` milliseconds. The
    /// untagged handle is waited on, not the `OVERLAPPED`'s tagged one.
    fn wait_done_for(&self, ms: u32) -> bool {
        // SAFETY: the event is ours and open.
        unsafe { WaitForSingleObject(self.slot.event(), ms) == WAIT_OBJECT_0 }
    }
}

impl Drop for Writer {
    fn drop(&mut self) {
        let in_flight = *self.in_flight.get_mut().unwrap_or_else(|p| p.into_inner());
        if in_flight {
            self.closed.store(true, Ordering::SeqCst);
            // SAFETY: as in `cancel`.
            let cancelled = unsafe { CancelIoEx(self.pipe, self.slot.overlapped.get()) } != 0
                || io::Error::last_os_error().raw_os_error() == Some(ERROR_NOT_FOUND as i32);
            // A cancelled (or finished) write ends promptly. One that could not
            // be cancelled, or did not end in time, may still be the system's:
            // its slot is leaked rather than the dropping thread (perhaps the
            // UI's) blocked on it.
            if !cancelled || !self.wait_done_for(DROP_WAIT_MS) {
                return;
            }
        }
        // SAFETY: no write uses the slot any more, and it is not used again.
        unsafe { ManuallyDrop::drop(&mut self.slot) };
    }
}

#[cfg(test)]
mod tests {
    use std::fs::{File, OpenOptions};
    use std::os::windows::fs::OpenOptionsExt;
    use std::os::windows::io::AsRawHandle;

    use tokio::io::AsyncReadExt;
    use tokio::net::windows::named_pipe::{NamedPipeServer, ServerOptions};
    use tokio::runtime::Runtime;
    use windows_sys::Win32::Foundation::{CloseHandle, WAIT_TIMEOUT};
    use windows_sys::Win32::Storage::FileSystem::FILE_FLAG_OVERLAPPED;
    use windows_sys::Win32::System::IO::{CreateIoCompletionPort, GetQueuedCompletionStatus};

    use super::*;

    /// A loopback pipe with a small inbound buffer, its client end opened
    /// overlapped and bound to a completion port of the test's own.
    struct Pipe {
        rt: Runtime,
        server: NamedPipeServer,
        client: File,
        port: HANDLE,
    }

    impl Pipe {
        fn new(tag: &str) -> Self {
            let name = format!(r"\\.\pipe\kst-write-{}-{tag}", std::process::id());
            let rt = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .unwrap();
            let server = {
                let _ctx = rt.enter();
                ServerOptions::new()
                    .first_pipe_instance(true)
                    .in_buffer_size(4096)
                    .create(&name)
                    .unwrap()
            };
            let client = OpenOptions::new()
                .read(true)
                .write(true)
                .custom_flags(FILE_FLAG_OVERLAPPED)
                .open(&name)
                .unwrap();
            rt.block_on(server.connect()).unwrap();
            // SAFETY: binds the open client handle to a new port.
            let port = unsafe {
                CreateIoCompletionPort(client.as_raw_handle() as HANDLE, ptr::null_mut(), 0, 1)
            };
            assert!(!port.is_null());
            Self {
                rt,
                server,
                client,
                port,
            }
        }

        fn read(&mut self, n: usize) -> Vec<u8> {
            let mut buf = vec![0; n];
            let server = &mut self.server;
            self.rt
                .block_on(async { server.read_exact(&mut buf).await })
                .unwrap();
            buf
        }

        /// Whether a completion packet is waiting on the port.
        fn packet(&self) -> bool {
            let (mut n, mut key, mut ov) = (0u32, 0usize, ptr::null_mut());
            // SAFETY: plain call with out-pointers to locals; no wait.
            let ok = unsafe { GetQueuedCompletionStatus(self.port, &mut n, &mut key, &mut ov, 0) };
            if ok == 0 && ov.is_null() {
                assert_eq!(
                    io::Error::last_os_error().raw_os_error(),
                    Some(WAIT_TIMEOUT as i32)
                );
                return false;
            }
            true
        }
    }

    impl Drop for Pipe {
        fn drop(&mut self) {
            // SAFETY: the port is ours.
            unsafe { CloseHandle(self.port) };
        }
    }

    // The writer's completions never reach the port the handle is bound to
    // (mio would take one for its own), done at once or in flight, while a
    // write issued without the tagged event does.
    #[test]
    fn writes_queue_no_completion_packet() {
        let mut pipe = Pipe::new("packets");
        let writer = Writer::new(pipe.client.as_raw_handle()).unwrap();
        assert_eq!(writer.try_start(b"small").unwrap(), Started::Done);
        let big = vec![b'x'; 64 * 1024];
        assert_eq!(writer.try_start(&big).unwrap(), Started::InFlight);
        assert_eq!(pipe.read(5), b"small");
        assert_eq!(pipe.read(big.len()), big);
        writer.finish().unwrap();
        assert!(!pipe.packet(), "a tagged write queued a packet");

        // The control: the same write with an untagged event posts one.
        let mut ov: OVERLAPPED = unsafe { std::mem::zeroed() };
        // SAFETY: a plain overlapped write of a static buffer with a local
        // `OVERLAPPED`, waited for (through the port) before either goes.
        unsafe {
            let ok = WriteFile(
                pipe.client.as_raw_handle() as HANDLE,
                b"raw".as_ptr(),
                3,
                ptr::null_mut(),
                &mut ov,
            );
            assert!(
                ok != 0
                    || io::Error::last_os_error().raw_os_error() == Some(ERROR_IO_PENDING as i32)
            );
        }
        assert_eq!(pipe.read(3), b"raw");
        let (mut n, mut key, mut got) = (0u32, 0usize, ptr::null_mut());
        // SAFETY: as in `packet`, waiting up to a few seconds.
        let ok = unsafe { GetQueuedCompletionStatus(pipe.port, &mut n, &mut key, &mut got, 5000) };
        assert!(ok != 0 && ptr::eq(got, &ov), "the control posted no packet");
        drop(writer);
    }

    // A write while another frame's write is in flight fails unstarted and
    // leaves that write's result to `finish`, which reports it for its frame.
    #[test]
    fn a_write_never_takes_another_frames_result() {
        let mut pipe = Pipe::new("claim");
        let writer = Writer::new(pipe.client.as_raw_handle()).unwrap();
        let big = vec![b'x'; 64 * 1024];
        assert_eq!(writer.try_start(&big).unwrap(), Started::InFlight);
        assert!(writer.write(b"later").is_err());
        assert_eq!(pipe.read(big.len()), big);
        writer.finish().unwrap();
        // Then the next frame goes out on its own.
        writer.write(b"later").unwrap();
        assert_eq!(pipe.read(5), b"later");
    }

    // A failed in-flight write is reported by `finish`, not by a later write.
    #[test]
    fn an_in_flight_failure_is_reported_for_its_own_frame() {
        let pipe = Pipe::new("fail");
        let writer = Writer::new(pipe.client.as_raw_handle()).unwrap();
        let big = vec![b'x'; 64 * 1024];
        assert_eq!(writer.try_start(&big).unwrap(), Started::InFlight);
        assert!(writer.write(b"later").is_err());
        pipe.server.disconnect().unwrap();
        assert!(
            writer.finish().is_err(),
            "the in-flight frame's own failure"
        );
        assert!(writer.finish().is_ok(), "reported once");
    }
}
