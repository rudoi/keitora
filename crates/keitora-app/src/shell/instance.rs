//! One app per data folder and build: a second launch hands off to the first (which
//! brings its window to the front) and exits.
//!
//! On Windows the first launch owns a named mutex (`Local\<name>`) and serves a named pipe
//! (`\\.\pipe\<name>`), both created before the window opens so a launch that races the
//! first one's start finds the pipe. A second launch sees the mutex, passes on its right to
//! take the foreground, writes `activate` down the pipe, waits for the first launch's
//! acknowledgement (so the request is never lost to a launch that exits first) and exits.
//! The pipe's accept loop runs on its own thread, never joined: it ends with the process.
//!
//! On macOS and Linux the first launch holds an advisory lock (`flock`) on `<name>.lock` and
//! serves a Unix socket `i-<hash>.sock` (short: a socket path has a hard length limit), both in
//! the app's data folder, which nothing cleans away and every launch on it finds whatever its
//! environment. A later launch finds the lock taken, writes `activate` to the socket and waits
//! for the acknowledgement, as on Windows. The lock ends with the process, so a crashed first
//! launch never holds the name; its stale socket is replaced. Before a macOS update reopens the
//! app, [`release`] gives the name up, so the reopened copy is the first. (macOS also keeps one
//! copy of a bundle running when it is opened from Finder; this covers launches from a
//! terminal.)

use std::time::Duration;

/// What a later launch asks of the first.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Request {
    /// Bring the window to the front.
    Activate,
}

const ACTIVATE: &str = "activate";
/// The first launch's reply once a request is queued.
const ACK: &[u8] = b"ok\n";

/// Parse a request line; anything unknown is ignored.
pub fn parse_request(bytes: &[u8]) -> Option<Request> {
    match std::str::from_utf8(bytes).ok()?.trim() {
        ACTIVATE => Some(Request::Activate),
        _ => None,
    }
}

/// How long a later launch keeps trying to reach the first one.
pub const HAND_OFF_TIMEOUT: Duration = Duration::from_secs(5);

/// This launch's place.
pub enum Instance {
    /// The first: it owns the name until it exits, and hears later launches' requests.
    Primary(Primary),
    /// A later launch: hand off and exit.
    Secondary,
}

/// The first launch's hold on the name.
pub struct Primary {
    /// Later launches' requests, in order.
    pub requests: async_channel::Receiver<Request>,
    /// The sender, kept when nothing serves the name (no pipe, or a platform without the
    /// check), so `requests` stays open rather than ending the app's hold.
    _unserved: Option<async_channel::Sender<Request>>,
    #[cfg(windows)]
    _mutex: win::Handle,
}

/// Give up this launch's name now, before the process ends: a macOS update reopens the app
/// while this copy is still quitting, and the reopened one must be the first. Elsewhere the
/// name ends with the process (Windows' installer relaunches only after this copy has exited).
pub fn release() {
    #[cfg(unix)]
    unix::release();
}

/// Take the name, or learn that an earlier launch holds it.
/// `data` is the app's data folder, where the Unix lock and socket live (Windows names the
/// mutex and pipe after `name` alone).
#[cfg(windows)]
pub fn acquire(name: &str, _data: &std::path::Path) -> std::io::Result<Instance> {
    win::acquire(name)
}

#[cfg(unix)]
pub fn acquire(name: &str, data: &std::path::Path) -> std::io::Result<Instance> {
    unix::acquire(data, name)
}

/// Ask the launch holding `name` to bring its window to the front.
#[cfg(windows)]
pub fn hand_off(name: &str, _data: &std::path::Path, timeout: Duration) -> std::io::Result<()> {
    win::hand_off(name, timeout)
}

#[cfg(unix)]
pub fn hand_off(name: &str, data: &std::path::Path, timeout: Duration) -> std::io::Result<()> {
    unix::hand_off(data, name, timeout)
}

#[cfg(unix)]
mod unix {
    use std::io::{self, BufRead, BufReader, Write};
    use std::os::fd::AsRawFd;
    use std::os::unix::net::{UnixListener, UnixStream};
    use std::path::{Path, PathBuf};
    use std::sync::Mutex;
    use std::time::{Duration, Instant};

    use super::{parse_request, Instance, Primary, ACK, ACTIVATE};

    /// The names this process holds: each lock file (unlocked when dropped) and its socket.
    static HELD: Mutex<Vec<(std::fs::File, PathBuf)>> = Mutex::new(Vec::new());

    /// The socket for `name`: short, since a socket path has a hard length limit.
    fn socket(dir: &Path, name: &str) -> PathBuf {
        let hash = keitora_core::digest::fnv1a64(name.as_bytes());
        dir.join(format!("i-{hash:016x}.sock"))
    }

    pub fn release() {
        let held = std::mem::take(&mut *HELD.lock().unwrap_or_else(|e| e.into_inner()));
        for (lock, sock) in held {
            let _ = std::fs::remove_file(sock);
            drop(lock);
        }
    }

    pub fn acquire(dir: &Path, name: &str) -> io::Result<Instance> {
        let lock = std::fs::OpenOptions::new()
            .create(true)
            .truncate(false)
            .write(true)
            .open(dir.join(format!("{name}.lock")))?;
        // SAFETY: flock on a descriptor this function owns; LOCK_NB never blocks.
        if unsafe { libc::flock(lock.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } != 0 {
            let e = io::Error::last_os_error();
            return match e.raw_os_error() {
                Some(libc::EWOULDBLOCK) => Ok(Instance::Secondary),
                _ => Err(e),
            };
        }
        // The lock is ours, so a socket left here is a crashed launch's.
        let sock = socket(dir, name);
        let _ = std::fs::remove_file(&sock);
        let (tx, requests) = async_channel::unbounded();
        let unserved = match UnixListener::bind(&sock) {
            Ok(listener) => {
                let serving = tx.clone();
                std::thread::Builder::new()
                    .name("single-instance".into())
                    .spawn(move || serve(&listener, &serving))?;
                None
            }
            Err(e) => {
                eprintln!("keitora-app: later launches can't reach this one: {e}");
                Some(tx)
            }
        };
        HELD.lock()
            .unwrap_or_else(|e| e.into_inner())
            .push((lock, sock));
        Ok(Instance::Primary(Primary {
            requests,
            _unserved: unserved,
        }))
    }

    /// Answer later launches until the app stops listening.
    fn serve(listener: &UnixListener, tx: &async_channel::Sender<super::Request>) {
        for conn in listener.incoming() {
            let Ok(mut conn) = conn else { continue };
            let _ = conn.set_read_timeout(Some(Duration::from_secs(1)));
            let mut line = String::new();
            if BufReader::new(&conn).read_line(&mut line).is_err() {
                continue;
            }
            if let Some(request) = parse_request(line.as_bytes()) {
                if tx.send_blocking(request).is_err() {
                    return;
                }
                let _ = conn.write_all(ACK);
            }
        }
    }

    pub fn hand_off(dir: &Path, name: &str, timeout: Duration) -> io::Result<()> {
        let sock = socket(dir, name);
        let deadline = Instant::now() + timeout;
        loop {
            match UnixStream::connect(&sock) {
                Ok(mut conn) => {
                    let left = deadline.saturating_duration_since(Instant::now());
                    conn.set_read_timeout(Some(left.max(Duration::from_millis(100))))?;
                    conn.write_all(format!("{ACTIVATE}\n").as_bytes())?;
                    let mut reply = String::new();
                    BufReader::new(&conn).read_line(&mut reply)?;
                    return if reply.as_bytes() == ACK {
                        Ok(())
                    } else {
                        Err(io::Error::other("the running launch didn't acknowledge"))
                    };
                }
                Err(e) if Instant::now() >= deadline => return Err(e),
                Err(_) => std::thread::sleep(Duration::from_millis(50)),
            }
        }
    }
}

#[cfg(windows)]
mod win {
    use std::io;
    use std::time::{Duration, Instant};

    use windows_sys::Win32::Foundation::{
        CloseHandle, GetLastError, ERROR_ALREADY_EXISTS, ERROR_FILE_NOT_FOUND, ERROR_PIPE_BUSY,
        ERROR_PIPE_CONNECTED, GENERIC_READ, GENERIC_WRITE, HANDLE, INVALID_HANDLE_VALUE,
    };
    use windows_sys::Win32::Storage::FileSystem::{
        CreateFileW, FlushFileBuffers, ReadFile, WriteFile, FILE_FLAG_FIRST_PIPE_INSTANCE,
        OPEN_EXISTING, PIPE_ACCESS_DUPLEX,
    };
    use windows_sys::Win32::System::Pipes::{
        ConnectNamedPipe, CreateNamedPipeW, DisconnectNamedPipe, WaitNamedPipeW,
        PIPE_READMODE_BYTE, PIPE_REJECT_REMOTE_CLIENTS, PIPE_TYPE_BYTE, PIPE_WAIT,
    };
    use windows_sys::Win32::System::Threading::CreateMutexW;
    use windows_sys::Win32::UI::WindowsAndMessaging::{AllowSetForegroundWindow, ASFW_ANY};

    use super::{parse_request, Instance, Primary, Request, ACK, ACTIVATE};

    /// A kernel handle, closed on drop.
    pub struct Handle(HANDLE);

    // The handle is only closed, from whichever thread drops it.
    unsafe impl Send for Handle {}

    impl Drop for Handle {
        fn drop(&mut self) {
            unsafe { CloseHandle(self.0) };
        }
    }

    fn wide(s: &str) -> Vec<u16> {
        s.encode_utf16().chain(std::iter::once(0)).collect()
    }

    fn pipe_path(name: &str) -> Vec<u16> {
        wide(&format!(r"\\.\pipe\{name}"))
    }

    pub fn acquire(name: &str) -> io::Result<Instance> {
        let mutex_name = wide(&format!(r"Local\{name}"));
        let mutex = unsafe { CreateMutexW(std::ptr::null(), 0, mutex_name.as_ptr()) };
        if mutex.is_null() {
            return Err(io::Error::last_os_error());
        }
        let existed = unsafe { GetLastError() } == ERROR_ALREADY_EXISTS;
        let mutex = Handle(mutex);
        if existed {
            return Ok(Instance::Secondary);
        }
        let (tx, requests) = async_channel::unbounded();
        let unserved = match serve(name) {
            Ok(pipe) => {
                std::thread::Builder::new()
                    .name("single-instance".into())
                    .spawn(move || accept_loop(pipe, tx))?;
                None
            }
            // Another process squats the name: nothing will hand off to us.
            Err(e) => {
                eprintln!("keitora-app: no single-instance pipe: {e}");
                Some(tx)
            }
        };
        Ok(Instance::Primary(Primary {
            requests,
            _unserved: unserved,
            _mutex: mutex,
        }))
    }

    /// The pipe's one instance, refused if anyone else already created the name.
    fn serve(name: &str) -> io::Result<Handle> {
        let path = pipe_path(name);
        let pipe = unsafe {
            CreateNamedPipeW(
                path.as_ptr(),
                PIPE_ACCESS_DUPLEX | FILE_FLAG_FIRST_PIPE_INSTANCE,
                PIPE_TYPE_BYTE | PIPE_READMODE_BYTE | PIPE_WAIT | PIPE_REJECT_REMOTE_CLIENTS,
                1,
                64,
                64,
                0,
                std::ptr::null(),
            )
        };
        if pipe == INVALID_HANDLE_VALUE {
            return Err(io::Error::last_os_error());
        }
        Ok(Handle(pipe))
    }

    /// Serve one client at a time for as long as the app lives.
    fn accept_loop(pipe: Handle, tx: async_channel::Sender<Request>) {
        loop {
            let connected = unsafe { ConnectNamedPipe(pipe.0, std::ptr::null_mut()) } != 0
                || unsafe { GetLastError() } == ERROR_PIPE_CONNECTED;
            if connected {
                let mut buf = [0u8; 64];
                let mut read = 0u32;
                let ok = unsafe {
                    ReadFile(
                        pipe.0,
                        buf.as_mut_ptr(),
                        buf.len() as u32,
                        &mut read,
                        std::ptr::null_mut(),
                    )
                } != 0;
                let req = ok.then(|| parse_request(&buf[..read as usize])).flatten();
                if let Some(req) = req {
                    if tx.send_blocking(req).is_err() {
                        return;
                    }
                    // Queued: tell the later launch, and let it read that before the
                    // disconnect drops anything unread.
                    let mut written = 0u32;
                    unsafe {
                        WriteFile(
                            pipe.0,
                            ACK.as_ptr(),
                            ACK.len() as u32,
                            &mut written,
                            std::ptr::null_mut(),
                        );
                        FlushFileBuffers(pipe.0);
                    }
                }
            }
            unsafe { DisconnectNamedPipe(pipe.0) };
        }
    }

    pub fn hand_off(name: &str, timeout: Duration) -> io::Result<()> {
        // This launch came from the user, so it may take the foreground; pass that on.
        unsafe { AllowSetForegroundWindow(ASFW_ANY) };
        let path = pipe_path(name);
        let until = Instant::now() + timeout;
        loop {
            let file = unsafe {
                CreateFileW(
                    path.as_ptr(),
                    GENERIC_READ | GENERIC_WRITE,
                    0,
                    std::ptr::null(),
                    OPEN_EXISTING,
                    0,
                    std::ptr::null_mut(),
                )
            };
            if file != INVALID_HANDLE_VALUE {
                let file = Handle(file);
                let line = format!("{ACTIVATE}\n");
                let mut written = 0u32;
                let ok = unsafe {
                    WriteFile(
                        file.0,
                        line.as_ptr(),
                        line.len() as u32,
                        &mut written,
                        std::ptr::null_mut(),
                    )
                } != 0;
                if !ok {
                    return Err(io::Error::last_os_error());
                }
                // Wait for the acknowledgement: the request is queued once it comes.
                let mut ack = [0u8; 8];
                let mut read = 0u32;
                let ok = unsafe {
                    ReadFile(
                        file.0,
                        ack.as_mut_ptr(),
                        ack.len() as u32,
                        &mut read,
                        std::ptr::null_mut(),
                    )
                } != 0;
                return if ok && ack[..read as usize] == *ACK {
                    Ok(())
                } else {
                    Err(io::Error::other("the running app did not acknowledge"))
                };
            }
            let err = unsafe { GetLastError() };
            let left = until.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return Err(io::Error::from_raw_os_error(err as i32));
            }
            match err {
                // The first launch is serving someone else.
                ERROR_PIPE_BUSY => {
                    let ms = left.as_millis().min(500) as u32;
                    unsafe { WaitNamedPipeW(path.as_ptr(), ms.max(1)) };
                }
                // Still starting (it holds the mutex but hasn't made the pipe yet).
                ERROR_FILE_NOT_FOUND => std::thread::sleep(Duration::from_millis(50)),
                _ => return Err(io::Error::from_raw_os_error(err as i32)),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    #[cfg(windows)]
    use std::path::Path;

    use super::*;

    #[test]
    fn only_activate_is_a_request() {
        assert_eq!(parse_request(b"activate\n"), Some(Request::Activate));
        assert_eq!(parse_request(b"  activate\r\n"), Some(Request::Activate));
        assert_eq!(parse_request(b"quit\n"), None);
        assert_eq!(parse_request(b""), None);
        assert_eq!(parse_request(&[0xff, 0xfe]), None);
    }

    #[cfg(windows)]
    fn unique(tag: &str) -> String {
        use std::sync::atomic::{AtomicU32, Ordering};
        static N: AtomicU32 = AtomicU32::new(0);
        format!(
            "keitora-app-test-{tag}-{}-{}",
            std::process::id(),
            N.fetch_add(1, Ordering::Relaxed)
        )
    }

    #[cfg(windows)]
    #[test]
    fn a_second_launch_finds_the_first_and_its_request_arrives() {
        let name = unique("instance");
        let Instance::Primary(first) = acquire(&name, Path::new("unused")).unwrap() else {
            panic!("the first launch is primary");
        };
        assert!(matches!(
            acquire(&name, Path::new("unused")).unwrap(),
            Instance::Secondary
        ));
        // A hand-off returns once its request is queued, never before.
        for _ in 0..2 {
            hand_off(&name, Path::new("unused"), Duration::from_secs(2)).unwrap();
            assert_eq!(first.requests.try_recv(), Ok(Request::Activate));
        }
        // Once the first is gone, the name is free again.
        drop(first);
        assert!(matches!(
            acquire(&name, Path::new("unused")).unwrap(),
            Instance::Primary(_)
        ));
    }

    #[cfg(unix)]
    #[test]
    fn on_unix_a_second_launch_finds_the_first_and_its_request_arrives() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path();
        let Instance::Primary(first) = unix::acquire(dir, "inst").unwrap() else {
            panic!("the first launch is primary");
        };
        assert!(matches!(
            unix::acquire(dir, "inst").unwrap(),
            Instance::Secondary
        ));
        // A hand-off returns once its request is queued, never before.
        for _ in 0..2 {
            unix::hand_off(dir, "inst", Duration::from_secs(2)).unwrap();
            assert_eq!(first.requests.try_recv(), Ok(Request::Activate));
        }
        // Once the first gives the name up (an update reopening the app), it is free again,
        // and its socket is gone.
        unix::release();
        assert!(std::fs::read_dir(dir).unwrap().all(|e| !e
            .unwrap()
            .file_name()
            .to_string_lossy()
            .ends_with(".sock")));
        // A child another test is spawning holds a copy of the lock's descriptor until it
        // execs, so the lock can stay taken for a moment after the release.
        let until = std::time::Instant::now() + Duration::from_secs(5);
        while !matches!(unix::acquire(dir, "inst").unwrap(), Instance::Primary(_)) {
            assert!(
                std::time::Instant::now() < until,
                "the name never came free"
            );
            std::thread::sleep(Duration::from_millis(10));
        }
        drop(first);
        unix::release();
    }

    #[cfg(unix)]
    #[test]
    fn on_unix_a_hand_off_with_nobody_listening_gives_up_after_its_timeout() {
        let tmp = tempfile::tempdir().unwrap();
        let t = std::time::Instant::now();
        assert!(unix::hand_off(tmp.path(), "nobody", Duration::from_millis(200)).is_err());
        assert!(t.elapsed() >= Duration::from_millis(200));
        assert!(t.elapsed() < Duration::from_secs(2));
    }

    #[cfg(windows)]
    #[test]
    fn a_hand_off_with_nobody_listening_gives_up_after_its_timeout() {
        let name = unique("nobody");
        let t = std::time::Instant::now();
        assert!(hand_off(&name, Path::new("unused"), Duration::from_millis(200)).is_err());
        assert!(t.elapsed() >= Duration::from_millis(200));
        assert!(t.elapsed() < Duration::from_secs(2));
    }
}
