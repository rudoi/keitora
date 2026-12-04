//! Whether anything listens on a Unix socket, and which process and user it is. Nothing is
//! ever sent.
//!
//! A listener too busy to take a connection answers as a dead one's leftover file does
//! (refused), so a refused socket is tried several times, and even then it may be a live
//! server's: the start record covers that.

use std::io;
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
use std::os::unix::fs::{FileTypeExt, MetadataExt};
use std::path::Path;
use std::time::Duration;

use super::process::{c_path, my_uid};
use crate::migrate::files::{private_dir_builder, replace_private};
use crate::server::isolation::{EndpointProbe, Peer};

/// How often a refused socket is tried.
const TRIES: u32 = 5;
/// The wait between two tries.
const BETWEEN: Duration = Duration::from_millis(100);
/// How long a connection under way may take.
const CONNECT_MS: libc::c_int = 1000;

/// One connection to `path`, or the system's error number. Never blocks past a second.
fn connect(path: &Path) -> Result<OwnedFd, i32> {
    let errno = || io::Error::last_os_error().raw_os_error().unwrap_or(0);
    // SAFETY: an all-zero address is valid plain data.
    let mut addr: libc::sockaddr_un = unsafe { std::mem::zeroed() };
    let text = c_path(path).ok_or(libc::EINVAL)?;
    let bytes = text.as_bytes();
    if bytes.is_empty() {
        return Err(libc::ENOENT);
    }
    if bytes.len() >= addr.sun_path.len() {
        return Err(libc::ENAMETOOLONG);
    }
    addr.sun_family = libc::AF_UNIX as libc::sa_family_t;
    for (to, from) in addr.sun_path.iter_mut().zip(bytes) {
        *to = *from as libc::c_char;
    }
    // SAFETY: a plain call; a negative result is an error.
    let fd = unsafe { libc::socket(libc::AF_UNIX, libc::SOCK_STREAM, 0) };
    if fd < 0 {
        return Err(errno());
    }
    // SAFETY: a new descriptor nothing else owns.
    let sock = unsafe { OwnedFd::from_raw_fd(fd) };
    // SAFETY: the descriptor is open.
    let set = unsafe {
        libc::fcntl(fd, libc::F_SETFD, libc::FD_CLOEXEC) != -1
            && libc::fcntl(fd, libc::F_SETFL, libc::O_NONBLOCK) != -1
    };
    if !set {
        return Err(errno());
    }
    let len = std::mem::size_of::<libc::sockaddr_un>() as libc::socklen_t;
    // SAFETY: `addr` is `len` bytes and NUL-terminated; the descriptor is open.
    if unsafe { libc::connect(fd, (&raw const addr).cast(), len) } == 0 {
        return Ok(sock);
    }
    match errno() {
        libc::EINPROGRESS | libc::EAGAIN | libc::EINTR => {}
        code => return Err(code),
    }
    let mut wait = libc::pollfd {
        fd,
        events: libc::POLLOUT,
        revents: 0,
    };
    // SAFETY: one valid entry.
    match unsafe { libc::poll(&mut wait, 1, CONNECT_MS) } {
        0 => return Err(libc::ETIMEDOUT),
        -1 => return Err(errno()),
        _ => {}
    }
    match option::<libc::c_int>(&sock, libc::SOL_SOCKET, libc::SO_ERROR) {
        Some(0) => Ok(sock),
        Some(code) => Err(code),
        None => Err(errno()),
    }
}

/// One socket option's value.
fn option<T: Copy + Default>(sock: &OwnedFd, level: libc::c_int, name: libc::c_int) -> Option<T> {
    let mut value = T::default();
    let size = std::mem::size_of::<T>() as libc::socklen_t;
    let mut len = size;
    // SAFETY: the buffer is `len` bytes; the descriptor is open.
    let r = unsafe {
        libc::getsockopt(
            sock.as_raw_fd(),
            level,
            name,
            (&raw mut value).cast(),
            &mut len,
        )
    };
    (r == 0 && len == size).then_some(value)
}

/// [`connect`], tried again while it is refused.
fn connect_patiently(path: &Path) -> Result<OwnedFd, i32> {
    let mut tries = 1;
    loop {
        match connect(path) {
            Err(libc::ECONNREFUSED) if tries < TRIES => {
                tries += 1;
                std::thread::sleep(BETWEEN);
            }
            r => return r,
        }
    }
}

/// Whether anything listens on `path`. Present and Absent are certain (but see the module
/// doc); everything else is doubt, with the system's error number.
pub fn probe(path: &Path) -> EndpointProbe {
    let doubt = |code: i32| EndpointProbe::Other(code as u32);
    let found = || std::fs::symlink_metadata(path);
    match connect_patiently(path) {
        Ok(_) => EndpointProbe::Present,
        Err(libc::ENOENT) => match found() {
            Err(e) if e.kind() == io::ErrorKind::NotFound => EndpointProbe::Absent,
            _ => doubt(libc::ENOENT),
        },
        Err(libc::ECONNREFUSED) => match found() {
            Ok(m) if m.file_type().is_socket() && m.uid() == my_uid() => EndpointProbe::Absent,
            _ => doubt(libc::ECONNREFUSED),
        },
        Err(code) => doubt(code),
    }
}

/// The process listening on `path` and the user it runs as; `None` when either can't be
/// read.
pub fn peer(path: &Path) -> Option<Peer> {
    let sock = connect_patiently(path).ok()?;
    let pid: libc::pid_t = option(&sock, libc::SOL_LOCAL, libc::LOCAL_PEERPID)?;
    let (mut uid, mut gid) = (0, 0);
    // SAFETY: two valid out-pointers; the descriptor is open.
    if unsafe { libc::getpeereid(sock.as_raw_fd(), &mut uid, &mut gid) } != 0 {
        return None;
    }
    Some(Peer {
        pid: u32::try_from(pid).ok().filter(|p| *p > 1)?,
        uid: Some(uid),
    })
}

/// Make `dir`, and the folders above it that are missing, for this user alone.
pub fn private_dir(dir: &Path) -> io::Result<()> {
    private_dir_builder().recursive(true).create(dir)
}

/// Whether `dir` is a real folder (no link), this user's, that nobody else can write in, and
/// none of `sockets` is a link.
pub fn check_private(dir: &Path, sockets: &[&Path]) -> Result<(), String> {
    let alone = std::fs::symlink_metadata(dir)
        .is_ok_and(|m| m.is_dir() && m.uid() == my_uid() && m.mode() & 0o022 == 0);
    if !alone {
        return Err(format!("{} must be yours alone (chmod 700)", dir.display()));
    }
    for s in sockets {
        match std::fs::symlink_metadata(s) {
            Ok(m) if m.file_type().is_symlink() => {
                return Err(format!("{} is a link", s.display()))
            }
            Ok(_) => {}
            Err(e) if e.kind() == io::ErrorKind::NotFound => {}
            Err(e) => return Err(format!("{} can't be read: {e}", s.display())),
        }
    }
    Ok(())
}

/// Whether `path` is a real folder (no link) of this user.
pub fn is_own_dir(path: &Path) -> bool {
    std::fs::symlink_metadata(path).is_ok_and(|m| m.is_dir() && m.uid() == my_uid())
}

/// Whether `path` is a socket (no link to one) of this user.
pub fn is_own_socket(path: &Path) -> bool {
    std::fs::symlink_metadata(path).is_ok_and(|m| m.file_type().is_socket() && m.uid() == my_uid())
}

/// Write `text` to a new file beside `path`, then rename it there: `path` is always whole.
pub fn replace_file(path: &Path, text: &str) -> io::Result<()> {
    replace_private(path, text.as_bytes(), false)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::server::mac::tests::dir;
    use std::os::unix::fs::{symlink, PermissionsExt};
    use std::os::unix::net::{UnixListener, UnixStream};

    #[test]
    fn only_a_real_folder_and_a_real_socket_count_as_ours() {
        let tmp = dir();
        let path = tmp.path().join("k.sock");
        let _listener = UnixListener::bind(&path).unwrap();
        let (linked, linked_dir) = (tmp.path().join("l.sock"), tmp.path().join("d"));
        symlink(&path, &linked).unwrap();
        symlink(tmp.path(), &linked_dir).unwrap();
        let file = tmp.path().join("f");
        std::fs::write(&file, "").unwrap();
        assert!(is_own_dir(tmp.path()) && is_own_socket(&path));
        assert!(!is_own_dir(&linked_dir) && !is_own_dir(&file) && !is_own_dir(&path));
        assert!(!is_own_socket(&linked) && !is_own_socket(&file));
        assert!(!is_own_socket(&tmp.path().join("none")));
        // Another user's.
        assert!(!is_own_dir(Path::new("/usr")));
    }

    #[test]
    fn a_live_socket_is_present_and_names_this_process_and_user() {
        let tmp = dir();
        let path = tmp.path().join("k.sock");
        let listener = UnixListener::bind(&path).unwrap();
        assert_eq!(probe(&path), EndpointProbe::Present);
        assert_eq!(
            peer(&path),
            Some(Peer {
                pid: std::process::id(),
                uid: Some(my_uid())
            })
        );
        // Closed, its file is left behind: nothing listens.
        drop(listener);
        assert!(path.exists());
        closed(&path);
        assert_eq!(peer(&path), None);
    }

    /// Nothing listens on `path` any more. A child another test is just forking holds a copy
    /// of every descriptor until it runs its program.
    fn closed(path: &Path) {
        crate::test_util::wait_until(
            "the socket is closed",
            Duration::from_secs(5),
            Duration::from_millis(10),
            || probe(path) == EndpointProbe::Absent,
        );
    }

    #[test]
    fn a_missing_socket_is_absent_and_anything_else_at_its_path_is_doubt() {
        let tmp = dir();
        let at = |n: &str| tmp.path().join(n);
        assert_eq!(probe(&at("missing")), EndpointProbe::Absent);
        std::fs::write(at("file"), "").unwrap();
        std::fs::create_dir(at("folder")).unwrap();
        symlink(at("nowhere"), at("dangling")).unwrap();
        drop(UnixListener::bind(at("dead")).unwrap());
        closed(&at("dead"));
        symlink(at("dead"), at("to-dead")).unwrap();
        let refused = EndpointProbe::Other(libc::ECONNREFUSED as u32);
        assert_eq!(
            probe(&at("file")),
            EndpointProbe::Other(libc::ENOTSOCK as u32)
        );
        assert!(matches!(probe(&at("folder")), EndpointProbe::Other(_)));
        assert_eq!(
            probe(&at("dangling")),
            EndpointProbe::Other(libc::ENOENT as u32)
        );
        assert_eq!(probe(&at("to-dead")), refused);
        assert_eq!(
            probe(&at(&"x".repeat(104))),
            EndpointProbe::Other(libc::ENAMETOOLONG as u32)
        );
        for n in ["missing", "file", "folder", "dangling", "to-dead"] {
            assert_eq!(peer(&at(n)), None, "{n}");
        }
    }

    #[test]
    fn a_socket_we_may_not_reach_is_doubt() {
        let tmp = dir();
        let inner = tmp.path().join("inner");
        std::fs::create_dir(&inner).unwrap();
        let path = inner.join("k.sock");
        let _listener = UnixListener::bind(&path).unwrap();
        std::fs::set_permissions(&inner, PermissionsExt::from_mode(0o000)).unwrap();
        let got = probe(&path);
        std::fs::set_permissions(&inner, PermissionsExt::from_mode(0o700)).unwrap();
        assert_eq!(got, EndpointProbe::Other(libc::EACCES as u32));
    }

    /// A listener with its queue full, and the connections that fill it.
    fn full(path: &Path) -> (UnixListener, Vec<UnixStream>) {
        let listener = UnixListener::bind(path).unwrap();
        let mut held = Vec::new();
        loop {
            match connect(path) {
                Ok(s) => held.push(UnixStream::from(s)),
                Err(libc::ECONNREFUSED) => break,
                Err(e) => panic!("unexpected error {e}"),
            }
            assert!(held.len() < 5000, "the queue never filled");
        }
        (listener, held)
    }

    /// The probe's limit: a live listener too busy to answer reads as a leftover file. The
    /// start record is what keeps such a server from being started over.
    #[test]
    fn a_listener_with_a_full_queue_reads_as_absent() {
        let tmp = dir();
        let path = tmp.path().join("k.sock");
        let _full = full(&path);
        assert_eq!(probe(&path), EndpointProbe::Absent);
        assert_eq!(peer(&path), None);
    }

    #[test]
    fn a_queue_drained_soon_after_is_present() {
        let tmp = dir();
        let path = tmp.path().join("k.sock");
        let (listener, held) = full(&path);
        let drain = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(200));
            let taken: Vec<_> = held.iter().map(|_| listener.accept().unwrap()).collect();
            (listener, taken, held)
        });
        assert_eq!(probe(&path), EndpointProbe::Present);
        drop(drain.join().unwrap());
    }

    #[test]
    fn many_probes_leave_no_descriptor_open() {
        let tmp = dir();
        let path = tmp.path().join("k.sock");
        let listener = UnixListener::bind(&path).unwrap();
        let takes = std::thread::spawn(move || {
            // Held a while: a peer that closes at once can't be read.
            let mut held = std::collections::VecDeque::new();
            for _ in 0..1000 {
                held.push_back(listener.accept().unwrap());
                if held.len() > 16 {
                    held.pop_front();
                }
            }
        });
        for _ in 0..500 {
            assert_eq!(probe(&path), EndpointProbe::Present);
            assert!(peer(&path).is_some());
        }
        takes.join().unwrap();
    }

    #[test]
    fn a_folder_must_be_this_users_alone_and_no_link() {
        let tmp = dir();
        let d = tmp.path().join("a").join("b");
        private_dir(&d).unwrap();
        private_dir(&d).unwrap();
        let mode = |p: &Path| std::fs::metadata(p).unwrap().mode() & 0o777;
        assert_eq!(mode(&d), 0o700);
        assert_eq!(mode(&tmp.path().join("a")), 0o700);
        assert_eq!(check_private(&d, &[&d.join("k.sock")]), Ok(()));
        for bad in [0o770, 0o707, 0o720, 0o702] {
            std::fs::set_permissions(&d, PermissionsExt::from_mode(bad)).unwrap();
            assert_eq!(
                check_private(&d, &[]),
                Err(format!("{} must be yours alone (chmod 700)", d.display())),
                "{bad:o}"
            );
        }
        std::fs::set_permissions(&d, PermissionsExt::from_mode(0o755)).unwrap();
        assert_eq!(check_private(&d, &[]), Ok(()), "readable is fine");
        let link = tmp.path().join("link");
        symlink(&d, &link).unwrap();
        assert!(check_private(&link, &[]).is_err());
        assert!(check_private(&tmp.path().join("missing"), &[]).is_err());
        // Another user's folder.
        assert!(check_private(Path::new("/usr/bin"), &[]).is_err());
        let sock = d.join("k.sock");
        symlink(d.join("nowhere"), &sock).unwrap();
        assert!(check_private(&d, &[&sock]).unwrap_err().contains("link"));
    }

    #[test]
    fn a_replaced_file_is_whole_private_and_leaves_nothing_beside_it() {
        let tmp = dir();
        let f = tmp.path().join("r.json");
        replace_file(&f, "one").unwrap();
        replace_file(&f, "two").unwrap();
        assert_eq!(std::fs::read_to_string(&f).unwrap(), "two");
        assert_eq!(std::fs::metadata(&f).unwrap().mode() & 0o777, 0o600);
        assert_eq!(std::fs::read_dir(tmp.path()).unwrap().count(), 1);
        // A link at its path is replaced, never written through.
        let other = tmp.path().join("other");
        std::fs::write(&other, "kept").unwrap();
        std::fs::remove_file(&f).unwrap();
        symlink(&other, &f).unwrap();
        replace_file(&f, "three").unwrap();
        assert_eq!(std::fs::read_to_string(&other).unwrap(), "kept");
        assert!(replace_file(&tmp.path().join("no").join("f"), "x").is_err());
    }
}
