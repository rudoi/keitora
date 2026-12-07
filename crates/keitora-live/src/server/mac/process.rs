//! What a process is (its program, start time and user), its descendants, waiting for it to
//! end, and ending it.
//!
//! A Mac has no handle that pins a process, so a PID may be reused between a look and a
//! kill. Every kill here starts a watch on the PID first, then looks, then asks the watch
//! whether the process ended meanwhile: only a process that ended and was replaced within
//! that last call could be hit.

use std::ffi::{CString, OsString};
use std::io;
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
use std::os::unix::ffi::{OsStrExt, OsStringExt};
use std::path::{Path, PathBuf};
use std::time::Duration;

use crate::server::isolation::{ExitWaiter, ProcessFacts, ProcessId};

/// The most processes a walk of descendants records.
pub const DESCENDANTS_MAX: usize = 4096;

/// This process's effective user.
pub fn my_uid() -> u32 {
    // SAFETY: takes nothing and can't fail.
    unsafe { libc::geteuid() }
}

/// `pid` as the system types it; `None` when no process can have it.
fn as_pid(pid: u32) -> Option<libc::pid_t> {
    libc::pid_t::try_from(pid).ok()
}

/// The system's record of a running process; `None` when it can't be read.
fn bsd_info(pid: libc::pid_t) -> Option<libc::proc_bsdinfo> {
    // SAFETY: an all-zero record is valid plain data.
    let mut info: libc::proc_bsdinfo = unsafe { std::mem::zeroed() };
    let size = std::mem::size_of::<libc::proc_bsdinfo>() as libc::c_int;
    // SAFETY: the buffer is `size` bytes and lives through the call.
    let n =
        unsafe { libc::proc_pidinfo(pid, libc::PROC_PIDTBSDINFO, 0, (&raw mut info).cast(), size) };
    (n == size && info.pbi_pid == pid as u32).then_some(info)
}

/// The program's path; empty when it can't be read (a deleted program has none).
fn program_path(pid: libc::pid_t) -> String {
    let mut buf = vec![0u8; 4 * 1024];
    // SAFETY: the buffer is as long as the call is told.
    let n = unsafe { libc::proc_pidpath(pid, buf.as_mut_ptr().cast(), buf.len() as u32) };
    match usize::try_from(n) {
        Ok(n) if n > 0 && n <= buf.len() => {
            buf.truncate(n);
            String::from_utf8(buf).unwrap_or_default()
        }
        _ => String::new(),
    }
}

/// What the system says of one mapped region of a process (`proc_regionwithpathinfo`).
#[repr(C)]
struct RegionPath {
    region: RegionInfo,
    file: libc::vnode_info_path,
}

/// `proc_regioninfo`.
#[repr(C)]
struct RegionInfo {
    protection: u32,
    max_protection: u32,
    inheritance: u32,
    flags: u32,
    offset: u64,
    behavior: u32,
    user_wired_count: u32,
    user_tag: u32,
    pages_resident: u32,
    pages_shared_now_private: u32,
    pages_swapped_out: u32,
    pages_dirtied: u32,
    ref_count: u32,
    shadow_depth: u32,
    share_mode: u32,
    private_pages_resident: u32,
    shared_pages_resident: u32,
    obj_id: u32,
    depth: u32,
    address: u64,
    size: u64,
}

/// `PROC_PIDREGIONPATHINFO`.
const REGION_PATH_INFO: libc::c_int = 8;
/// How many mapped regions a look for the program's own file goes through.
const REGIONS_MAX: usize = 256;

/// Whether `pid` runs the very file that is at `path` now. The system goes on naming a
/// program's old path after another file took its place there, so an equal path alone
/// doesn't show it: the file mapped into the process is compared with the one at `path`.
/// `false` when it can't be told.
pub fn runs_file(pid: u32, path: &Path) -> bool {
    use std::os::unix::fs::MetadataExt;
    let Some(raw) = as_pid(pid) else { return false };
    let Ok(want) = std::fs::metadata(path) else {
        return false;
    };
    let named = program_path(raw);
    if named.is_empty() {
        return false;
    }
    let mut address = 0u64;
    for _ in 0..REGIONS_MAX {
        // SAFETY: an all-zero record is valid plain data.
        let mut r: RegionPath = unsafe { std::mem::zeroed() };
        let size = std::mem::size_of::<RegionPath>() as libc::c_int;
        // SAFETY: the buffer is `size` bytes and lives through the call.
        let n = unsafe {
            libc::proc_pidinfo(raw, REGION_PATH_INFO, address, (&raw mut r).cast(), size)
        };
        if n != size {
            return false;
        }
        // The path is NUL-terminated, or fills the whole field.
        let mapped: Vec<u8> = r
            .file
            .vip_path
            .iter()
            .flatten()
            .map(|c| *c as u8)
            .take_while(|b| *b != 0)
            .collect();
        if mapped == named.as_bytes() {
            let stat = &r.file.vip_vi.vi_stat;
            return u64::from(stat.vst_dev) == want.dev() && stat.vst_ino == want.ino();
        }
        let Some(next) = r.region.address.checked_add(r.region.size) else {
            return false;
        };
        if next <= address {
            return false;
        }
        address = next;
    }
    false
}

/// Whether `pid`, whose record can't be read, is certainly gone: no such process, or our own
/// child that has exited and waits to be reaped.
fn is_gone(pid: libc::pid_t) -> bool {
    if pid <= 0 {
        return false;
    }
    // SAFETY: signal 0 sends nothing; `pid` is one positive PID.
    if unsafe { libc::kill(pid, 0) } == -1
        && io::Error::last_os_error().raw_os_error() == Some(libc::ESRCH)
    {
        return true;
    }
    has_exited_child(pid)
}

/// Whether `pid` is our own child and has exited; it is left to be reaped.
pub(crate) fn has_exited_child(pid: libc::pid_t) -> bool {
    // SAFETY: an all-zero siginfo is valid plain data.
    let mut info: libc::siginfo_t = unsafe { std::mem::zeroed() };
    // SAFETY: a valid out-pointer; WNOWAIT leaves the child to its owner.
    let r = unsafe {
        libc::waitid(
            libc::P_PID,
            pid as libc::id_t,
            &mut info,
            libc::WEXITED | libc::WNOHANG | libc::WNOWAIT,
        )
    };
    r == 0 && info.si_pid == pid
}

/// When the recorded process started, in microseconds since 1970.
fn start_time(info: &libc::proc_bsdinfo) -> u64 {
    info.pbi_start_tvsec
        .saturating_mul(1_000_000)
        .saturating_add(info.pbi_start_tvusec)
}

/// A process that runs, and of which nothing more is known.
fn unknown() -> ProcessFacts {
    ProcessFacts {
        alive: true,
        image: String::new(),
        start_time: 0,
        uid: None,
    }
}

/// The facts of `pid`. `None` means it is gone (or a zombie), and nothing else: a process
/// that can't be read is alive, with an empty program path.
pub fn facts(pid: u32) -> Option<ProcessFacts> {
    let raw = as_pid(pid)?;
    for _ in 0..2 {
        let read = || match bsd_info(raw) {
            Some(i) if i.pbi_status == libc::SZOMB => Err(None),
            Some(i) => Ok(i),
            None if is_gone(raw) => Err(None),
            None => Err(Some(unknown())),
        };
        let before = match read() {
            Ok(i) => i,
            Err(answer) => return answer,
        };
        let image = program_path(raw);
        let after = match read() {
            Ok(i) => i,
            Err(answer) => return answer,
        };
        if start_time(&before) == start_time(&after) {
            return Some(ProcessFacts {
                alive: true,
                image,
                start_time: start_time(&after),
                uid: (after.pbi_uid == after.pbi_ruid).then_some(after.pbi_uid),
            });
        }
    }
    Some(unknown())
}

/// `path` as the system spells it when it names a process's program: the plain file there is
/// opened and the system asked for its path.
pub fn kernel_path(path: &Path) -> io::Result<PathBuf> {
    use std::os::unix::fs::OpenOptionsExt;
    let file = std::fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NONBLOCK)
        .open(path)?;
    if !file.metadata()?.is_file() {
        return Err(io::Error::other(format!(
            "{} is not a file",
            path.display()
        )));
    }
    let mut buf = vec![0u8; libc::PATH_MAX as usize];
    // SAFETY: F_GETPATH writes at most PATH_MAX bytes, NUL included; the descriptor is open.
    if unsafe { libc::fcntl(file.as_raw_fd(), libc::F_GETPATH, buf.as_mut_ptr()) } == -1 {
        return Err(io::Error::last_os_error());
    }
    let end = buf.iter().position(|&b| b == 0).unwrap_or(buf.len());
    buf.truncate(end);
    if buf.is_empty() {
        return Err(io::Error::other("the system names no path for it"));
    }
    Ok(PathBuf::from(OsString::from_vec(buf)))
}

/// A watch for one process's end.
pub(crate) struct ExitWatch {
    queue: OwnedFd,
}

impl ExitWatch {
    /// Watch `pid`; an error when it can't be watched (it is gone).
    pub(crate) fn on(pid: u32) -> io::Result<ExitWatch> {
        let pid = as_pid(pid)
            .filter(|p| *p > 0)
            .ok_or_else(|| io::Error::other("no such process"))?;
        // SAFETY: takes nothing; a negative result is an error.
        let fd = unsafe { libc::kqueue() };
        if fd < 0 {
            return Err(io::Error::last_os_error());
        }
        // SAFETY: a new descriptor nothing else owns.
        let queue = unsafe { OwnedFd::from_raw_fd(fd) };
        let change = libc::kevent {
            ident: pid as libc::uintptr_t,
            filter: libc::EVFILT_PROC,
            flags: libc::EV_ADD,
            fflags: libc::NOTE_EXIT,
            data: 0,
            udata: std::ptr::null_mut(),
        };
        // SAFETY: one valid change, no events asked for.
        let r = unsafe {
            libc::kevent(
                queue.as_raw_fd(),
                &change,
                1,
                std::ptr::null_mut(),
                0,
                std::ptr::null(),
            )
        };
        if r == -1 {
            return Err(io::Error::last_os_error());
        }
        Ok(ExitWatch { queue })
    }

    /// Whether the process ended within `limit` (`None`: wait for it).
    pub(crate) fn ended(&self, limit: Option<Duration>) -> io::Result<bool> {
        let until = limit.map(|l| std::time::Instant::now() + l);
        loop {
            let left = until.map(|u| u.saturating_duration_since(std::time::Instant::now()));
            let spec = left.map(|l| libc::timespec {
                tv_sec: l.as_secs() as libc::time_t,
                tv_nsec: libc::c_long::from(l.subsec_nanos() as i32),
            });
            // SAFETY: an all-zero event is valid plain data.
            let mut event: libc::kevent = unsafe { std::mem::zeroed() };
            // SAFETY: room for one event; the timeout lives through the call.
            let n = unsafe {
                libc::kevent(
                    self.queue.as_raw_fd(),
                    std::ptr::null(),
                    0,
                    &mut event,
                    1,
                    spec.as_ref().map_or(std::ptr::null(), std::ptr::from_ref),
                )
            };
            match n {
                -1 => {
                    let e = io::Error::last_os_error();
                    if e.kind() != io::ErrorKind::Interrupted {
                        return Err(e);
                    }
                }
                0 => return Ok(false),
                _ if event.flags & libc::EV_ERROR != 0 => {
                    return Err(io::Error::from_raw_os_error(event.data as i32))
                }
                _ => return Ok(true),
            }
        }
    }
}

/// A waiter that blocks until the process `id` ends. It gives no exit code: only a parent
/// can read one. Refused when `id` is gone or its PID is another process now.
pub fn exit_waiter(id: ProcessId) -> io::Result<ExitWaiter> {
    let watch = ExitWatch::on(id.pid)?;
    match facts(id.pid) {
        Some(f) if f.start_time != 0 && f.start_time == id.start_time => {}
        _ => {
            return Err(io::Error::other(format!(
                "{} is gone or another process now",
                id.pid
            )))
        }
    }
    Ok(Box::new(move || {
        let _ = watch.ended(None);
        None
    }))
}

/// What a process must be, right before it is ended.
#[derive(Debug, Clone, Copy)]
pub enum Expect<'a> {
    /// This user's, and running exactly the program at this path (as [`kernel_path`]), the
    /// file there now.
    Program(&'a Path),
    /// This user's: a descendant recorded by its PID and start time.
    Descendant,
    /// This user's, and still reported as running exactly this path (empty: none can be read),
    /// whatever file is there now: a server adopted by its launch record after an update
    /// replaced or moved its program's file, so the file can no longer show it.
    Reported(&'a Path),
}

/// End the one process `id` (`SIGKILL`), once it is certainly the one meant. The failure of
/// any check is an error, and nothing is ended.
pub fn kill(id: ProcessId, expect: Expect<'_>) -> io::Result<()> {
    let refuse = |why: &str| {
        Err(io::Error::other(format!(
            "{} was left alone: {why}",
            id.pid
        )))
    };
    let Some(raw) = as_pid(id.pid).filter(|p| *p > 1) else {
        return refuse("no process to end");
    };
    // SAFETY: both take nothing and can't fail.
    let (me, parent) = unsafe { (libc::getpid(), libc::getppid()) };
    if raw == me || raw == parent {
        return refuse("it is this process or the one that started it");
    }
    let watch = match ExitWatch::on(id.pid) {
        Ok(w) => w,
        Err(e) => return refuse(&format!("it can't be watched ({e})")),
    };
    let Some(f) = facts(id.pid) else {
        return refuse("it already ended");
    };
    if !f.alive || f.uid != Some(my_uid()) {
        return refuse("it is not this user's, or can't be read");
    }
    if f.start_time == 0 || f.start_time != id.start_time {
        return refuse("it is another process now");
    }
    if let Expect::Program(image) = expect {
        if f.image.is_empty() || f.image.as_bytes() != image.as_os_str().as_bytes() {
            return refuse(&format!("it runs {:?}", f.image));
        }
        if !runs_file(id.pid, image) {
            return refuse("its program was replaced");
        }
    }
    if let Expect::Reported(image) = expect {
        if f.image.as_bytes() != image.as_os_str().as_bytes() {
            return refuse(&format!("it runs {:?}", f.image));
        }
    }
    match watch.ended(Some(Duration::ZERO)) {
        Ok(false) => {}
        Ok(true) => return refuse("it already ended"),
        Err(e) => return refuse(&format!("its watch failed ({e})")),
    }
    // SAFETY: one positive PID, checked above.
    if unsafe { libc::kill(raw, libc::SIGKILL) } == -1 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

/// The processes of this user, whoever started them; `None` when they can't be listed.
pub fn of_this_user() -> Option<Vec<u32>> {
    const UID_ONLY: u32 = 4;
    let call = |buf: *mut libc::c_void, bytes: libc::c_int| {
        // SAFETY: the buffer is `bytes` long (or null to ask for the size) and lives through
        // the call.
        unsafe { libc::proc_listpids(UID_ONLY, my_uid(), buf, bytes) }
    };
    let want = call(std::ptr::null_mut(), 0);
    if want <= 0 {
        return None;
    }
    // Room for those that start meanwhile.
    let mut buf = vec![0 as libc::pid_t; want as usize / std::mem::size_of::<libc::pid_t>() + 256];
    let bytes = libc::c_int::try_from(std::mem::size_of_val(buf.as_slice())).ok()?;
    let got = call(buf.as_mut_ptr().cast(), bytes);
    if got <= 0 || got >= bytes {
        return None;
    }
    Some(
        buf.into_iter()
            .take(got as usize / std::mem::size_of::<libc::pid_t>())
            .filter_map(|p| u32::try_from(p).ok().filter(|p| *p > 0))
            .collect(),
    )
}

/// The arguments `pid` was started with, its program's own name first; `None` when they
/// can't be read.
pub fn args(pid: u32) -> Option<Vec<String>> {
    let mut name = [libc::CTL_KERN, libc::KERN_PROCARGS2, as_pid(pid)?];
    let mut size = 0usize;
    let mut call = |buf: *mut libc::c_void, size: &mut usize| {
        // SAFETY: the name has three parts; the buffer is `size` bytes, or null to ask for it.
        unsafe { libc::sysctl(name.as_mut_ptr(), 3, buf, size, std::ptr::null_mut(), 0) }
    };
    if call(std::ptr::null_mut(), &mut size) != 0 {
        return None;
    }
    let mut buf = vec![0u8; size];
    if call(buf.as_mut_ptr().cast(), &mut size) != 0 {
        return None;
    }
    buf.truncate(size);
    parse_args(&buf)
}

/// The arguments in a `KERN_PROCARGS2` answer: their count, the program's path, padding,
/// then each one, all ended by a NUL.
fn parse_args(buf: &[u8]) -> Option<Vec<String>> {
    let count = i32::from_ne_bytes(buf.get(..4)?.try_into().ok()?);
    let count = usize::try_from(count).ok()?;
    let rest = &buf[4..];
    let path = rest.iter().position(|b| *b == 0)?;
    let rest = &rest[path..];
    let start = rest.iter().position(|b| *b != 0).unwrap_or(rest.len());
    let mut words = rest[start..].split(|b| *b == 0);
    let mut out = Vec::new();
    for _ in 0..count {
        out.push(String::from_utf8_lossy(words.next()?).into_owned());
    }
    Some(out)
}

/// One process under another, as a walk recorded it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Descendant {
    pub id: ProcessId,
    pub parent: u32,
}

/// Lists the PIDs whose parent is `pid` into `buf`, which is zeroed first. Returns what the
/// call answered and how many PIDs it filled in.
fn list_children(pid: libc::pid_t, buf: &mut [libc::pid_t]) -> (libc::c_int, usize) {
    buf.fill(0);
    let bytes = std::mem::size_of_val(buf) as libc::c_int;
    // SAFETY: the buffer is `bytes` long and lives through the call.
    let n = unsafe { libc::proc_listchildpids(pid, buf.as_mut_ptr().cast(), bytes) };
    // The buffer starts zeroed, so what the call filled ends at the first zero.
    (n, buf.iter().take_while(|p| **p > 0).count())
}

/// The PIDs whose parent is `pid`.
#[cfg(test)]
fn children(pid: libc::pid_t) -> Vec<u32> {
    let mut buf = vec![0 as libc::pid_t; DESCENDANTS_MAX];
    let (n, listed) = list_children(pid, &mut buf);
    if n <= 0 {
        return Vec::new();
    }
    buf.into_iter()
        .take(listed)
        .filter_map(|p| u32::try_from(p).ok())
        .collect()
}

/// The processes under `pid`, parents first, at most [`DESCENDANTS_MAX`]. One whose record
/// can't be read is left out.
pub fn descendants(pid: u32) -> Vec<Descendant> {
    walk(pid, false).unwrap_or_default()
}

/// The processes under `pid`, parents first, or `None` when that may not be all of them: a
/// list that can't be read or is cut short, or a live process whose record can't be read.
///
/// A process caught starting can't be read for a moment, so the walk is tried a few times.
pub fn all_descendants(pid: u32) -> Option<Vec<Descendant>> {
    (0..5).find_map(|i| {
        if i > 0 {
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        walk(pid, true)
    })
}

/// The processes under `pid`, parents first, found one level at a time.
///
/// Lenient (`strict` false): a process whose record can't be read is skipped, and the walk
/// stops at [`DESCENDANTS_MAX`] with what it has; it always answers `Some`.
/// Strict: `None` when a list can't be read or would pass [`DESCENDANTS_MAX`], or a live
/// process's record can't be read.
fn walk(pid: u32, strict: bool) -> Option<Vec<Descendant>> {
    let mut found: Vec<Descendant> = Vec::new();
    let mut seen = std::collections::HashSet::from([pid]);
    let mut next = vec![pid];
    let mut buf = vec![0 as libc::pid_t; DESCENDANTS_MAX];
    while let Some(parent) = next.pop() {
        let Some(raw) = as_pid(parent) else {
            if strict {
                return None;
            }
            continue;
        };
        let (n, mut listed) = list_children(raw, &mut buf);
        if strict {
            // A parent that went between has none left to list.
            if n < 0 && facts(parent).is_some_and(|f| f.alive) {
                return None;
            }
            if listed >= DESCENDANTS_MAX || found.len() + listed > DESCENDANTS_MAX {
                return None;
            }
        } else if n <= 0 {
            listed = 0;
        }
        for &child in &buf[..listed] {
            if !strict && found.len() >= DESCENDANTS_MAX {
                return Some(found);
            }
            let child = match u32::try_from(child) {
                Ok(c) => c,
                Err(_) if strict => return None,
                Err(_) => continue,
            };
            if !seen.insert(child) {
                continue;
            }
            let start_time = if strict {
                let Some(f) = facts(child).filter(|f| f.alive) else {
                    continue;
                };
                if f.start_time == 0 {
                    return None;
                }
                f.start_time
            } else {
                let Some(f) = facts(child).filter(|f| f.start_time != 0) else {
                    continue;
                };
                f.start_time
            };
            found.push(Descendant {
                id: ProcessId {
                    pid: child,
                    start_time,
                },
                parent,
            });
            next.push(child);
        }
    }
    Some(found)
}

/// A process nobody started any more that runs the program at `exe`.
#[cfg(test)]
pub(crate) fn orphan_running(exe: &Path) -> Option<u32> {
    children(1)
        .into_iter()
        .find(|pid| facts(*pid).is_some_and(|f| Path::new(&f.image) == exe))
}

/// `path` as a C string; `None` when it holds a NUL.
pub(crate) fn c_path(path: &Path) -> Option<CString> {
    CString::new(path.as_os_str().as_bytes()).ok()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::server::mac::tests::{copied_program, dir, Kid};

    fn id_of(pid: u32) -> ProcessId {
        ProcessId {
            pid,
            start_time: facts(pid).expect("it runs").start_time,
        }
    }

    fn program() -> PathBuf {
        kernel_path(&std::env::current_exe().unwrap()).unwrap()
    }

    /// The end of a process is told a moment before the system lets go of it: until then it
    /// reads as alive, never as something else.
    fn reads_as_gone(pid: u32) {
        crate::test_util::wait_until(
            "the process is gone",
            Duration::from_secs(5),
            Duration::from_millis(5),
            || facts(pid).is_none(),
        );
    }

    #[test]
    fn arguments_read_as_they_were_given() {
        let mine: Vec<String> = std::env::args().collect();
        assert_eq!(args(std::process::id()).unwrap(), mine);
        assert_eq!(args(0), None);
        assert_eq!(args(u32::MAX), None);
        let mut buf = 2i32.to_ne_bytes().to_vec();
        buf.extend(b"/b/herdr\0\0\0\0herdr\0server\0HOME=/x\0");
        assert_eq!(parse_args(&buf).unwrap(), ["herdr", "server"]);
        for bad in [&b""[..], b"\x01", b"\x01\0\0\0nothing ends this"] {
            assert_eq!(parse_args(bad), None);
        }
        assert!(of_this_user().unwrap().contains(&std::process::id()));
    }

    #[test]
    fn this_process_reads_as_itself_the_same_twice() {
        let me = facts(std::process::id()).unwrap();
        assert!(me.alive);
        assert_eq!(me.uid, Some(my_uid()));
        assert_eq!(Path::new(&me.image), program());
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_micros() as u64;
        assert!(me.start_time < now && now - me.start_time < 24 * 3600 * 1_000_000);
        assert_eq!(facts(std::process::id()), Some(me));
    }

    #[test]
    fn a_child_is_alive_then_a_zombie_then_gone() {
        let mut kid = Kid::start();
        let f = facts(kid.pid()).unwrap();
        assert!(f.alive && f.uid == Some(my_uid()));
        assert_eq!(Path::new(&f.image), program());
        let watch = ExitWatch::on(kid.pid()).unwrap();
        kid.end();
        assert!(watch.ended(Some(Duration::from_secs(10))).unwrap());
        // Not reaped yet.
        reads_as_gone(kid.pid());
        assert!(has_exited_child(kid.pid() as libc::pid_t));
        kid.reap();
        assert_eq!(facts(kid.pid()), None, "reaped");
    }

    #[test]
    fn a_pid_no_process_can_have_is_gone_and_one_we_may_not_read_is_not() {
        // Past the largest PID macOS gives out, and past what the system can type.
        for pid in [100_000, u32::MAX] {
            assert_eq!(facts(pid), None, "{pid}");
        }
        // The kernel's own.
        let f = facts(0).expect("never gone");
        assert!(f.alive && f.image.is_empty() && f.uid.is_none());
        // launchd belongs to another user.
        let f = facts(1).expect("never gone");
        assert!(f.alive && f.uid != Some(my_uid()), "{f:?}");
    }

    #[test]
    fn a_moved_program_has_its_new_path_and_a_deleted_one_has_none() {
        let tmp = dir();
        let before = tmp.path().join("before");
        std::fs::create_dir(&before).unwrap();
        let exe = copied_program(&before, "kid");
        let kid = Kid::of(&exe);
        let start = facts(kid.pid()).unwrap().start_time;
        assert_eq!(
            Path::new(&facts(kid.pid()).unwrap().image),
            kernel_path(&exe).unwrap()
        );
        let after = tmp.path().join("after");
        std::fs::rename(&before, &after).unwrap();
        let moved = after.join("kid");
        assert!(runs_file(kid.pid(), &moved));
        assert!(!runs_file(kid.pid(), &exe));
        assert_eq!(
            Path::new(&facts(kid.pid()).unwrap().image),
            kernel_path(&moved).unwrap()
        );
        std::fs::remove_file(&moved).unwrap();
        let f = facts(kid.pid()).expect("it still runs");
        assert!(f.alive && f.image.is_empty(), "{f:?}");
        assert_eq!((f.start_time, f.uid), (start, Some(my_uid())));
        // With no path it matches nothing, so it is never ended.
        let id = ProcessId {
            pid: kid.pid(),
            start_time: start,
        };
        assert!(kill(id, Expect::Program(&moved)).is_err());
        assert!(kill(id, Expect::Program(Path::new(""))).is_err());
        assert!(facts(kid.pid()).is_some());
    }

    /// The system still names the old path for a program another file took the place of, so
    /// the file itself is compared.
    #[test]
    fn a_replaced_program_is_not_the_file_at_its_path() {
        let tmp = dir();
        let exe = copied_program(tmp.path(), "kid");
        let kid = Kid::of(&exe);
        assert!(runs_file(kid.pid(), &exe));
        // A copy is another file.
        assert!(!runs_file(kid.pid(), &copied_program(tmp.path(), "copy")));
        assert!(!runs_file(kid.pid(), &tmp.path().join("missing")));
        let other = tmp.path().join("other");
        std::fs::write(&other, "x").unwrap();
        std::fs::rename(&other, &exe).unwrap();
        let f = facts(kid.pid()).expect("it still runs");
        assert!(f.alive, "{f:?}");
        assert!(!runs_file(kid.pid(), &exe));
        let id = id_of(kid.pid());
        assert!(kill(id, Expect::Program(&kernel_path(&exe).unwrap())).is_err());
        assert!(facts(kid.pid()).is_some(), "left alone");
    }

    #[test]
    fn a_kernel_path_follows_links_and_refuses_what_is_no_file() {
        let tmp = dir();
        let file = tmp.path().join("f");
        std::fs::write(&file, "x").unwrap();
        let link = tmp.path().join("l");
        std::os::unix::fs::symlink(&file, &link).unwrap();
        assert_eq!(kernel_path(&link).unwrap(), kernel_path(&file).unwrap());
        assert!(kernel_path(tmp.path()).is_err());
        assert!(kernel_path(&tmp.path().join("missing")).is_err());
    }

    #[test]
    fn a_wait_ends_with_its_process_and_not_before() {
        let mut kid = Kid::start();
        let id = id_of(kid.pid());
        let watch = ExitWatch::on(kid.pid()).unwrap();
        assert!(!watch.ended(Some(Duration::from_millis(50))).unwrap());
        let wait = exit_waiter(id).unwrap();
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || tx.send(wait()).unwrap());
        assert!(rx.recv_timeout(Duration::from_millis(100)).is_err());
        kid.end();
        assert_eq!(rx.recv_timeout(Duration::from_secs(10)), Ok(None));
        // Ended, whether reaped or not: no waiter.
        assert!(exit_waiter(id).is_err());
        kid.reap();
        assert!(exit_waiter(id).is_err());
    }

    #[test]
    fn a_wait_on_another_start_time_is_refused() {
        let kid = Kid::start();
        let mut id = id_of(kid.pid());
        id.start_time += 1;
        assert!(exit_waiter(id).is_err());
        id.start_time = 0;
        assert!(exit_waiter(id).is_err());
    }

    #[test]
    fn a_kill_refuses_everything_but_the_process_it_was_given() {
        let exe = program();
        let at = |pid, start_time| ProcessId { pid, start_time };
        let me = facts(std::process::id()).unwrap();
        // SAFETY: takes nothing and can't fail.
        let parent = unsafe { libc::getppid() } as u32;
        let parent_start = facts(parent).map_or(0, |f| f.start_time);
        for id in [
            at(0, 1),
            at(1, 1),
            at(u32::MAX, 1),
            at(std::process::id(), me.start_time),
            at(parent, parent_start),
        ] {
            assert!(kill(id, Expect::Program(&exe)).is_err(), "{id:?}");
            assert!(kill(id, Expect::Descendant).is_err(), "{id:?}");
        }
        let mut kid = Kid::start();
        let id = id_of(kid.pid());
        let wrong_start = at(id.pid, id.start_time + 1);
        assert!(kill(id, Expect::Program(Path::new("/bin/zsh"))).is_err());
        assert!(kill(wrong_start, Expect::Program(&exe)).is_err());
        assert!(kill(wrong_start, Expect::Descendant).is_err());
        assert!(kill(at(id.pid, 0), Expect::Descendant).is_err());
        assert!(facts(kid.pid()).is_some(), "still runs");
        kid.end();
        kid.reap();
        assert!(kill(id, Expect::Program(&exe)).is_err(), "already ended");
    }

    #[test]
    fn a_kill_ends_our_own_child_with_the_right_program_and_start_time() {
        let mut kid = Kid::start();
        let watch = ExitWatch::on(kid.pid()).unwrap();
        kill(id_of(kid.pid()), Expect::Program(&program())).unwrap();
        assert!(watch.ended(Some(Duration::from_secs(10))).unwrap());
        reads_as_gone(kid.pid());
        kid.reap();
    }

    #[test]
    fn the_walk_finds_our_children() {
        let kid = Kid::start();
        let found = descendants(std::process::id());
        let mine = found
            .iter()
            .find(|d| d.id.pid == kid.pid())
            .expect("the child is recorded");
        assert_eq!(mine.parent, std::process::id());
        assert_eq!(mine.id, id_of(kid.pid()));
        assert!(descendants(kid.pid()).is_empty());
        let all = all_descendants(std::process::id()).unwrap();
        assert!(all.contains(mine));
        assert_eq!(all_descendants(kid.pid()), Some(Vec::new()));
        assert_eq!(all_descendants(0), None);
    }
}
