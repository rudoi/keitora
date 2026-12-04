//! Starting a server: detached, so that it outlives this process, or kill-on-close, so that
//! it ends with it.
//!
//! - **Detached:** it leads a session of its own, and a thread reaps it once it ends.
//! - **Kill-on-close:** it only leads a process group (a session leader calls itself
//!   detached, which a kill-on-close server must not be). A small watcher process, made
//!   before the server runs its first instruction, ends it when this process goes away
//!   without doing so.
//!
//! Every pane of a server runs in a session of its own, so no group holds them all:
//! [`MacGroup`] records the server's descendants and ends each by its PID and start time. A
//! program that left the tree before it was recorded can survive, and a watcher's kill ends
//! no pane itself (the terminal closing under it does). So kill-on-close is for tests and
//! launchers, never the app's default.
//!
//! What runs between fork and exec makes only calls that are safe there: no allocation, no
//! lock, no Rust I/O.

use std::collections::HashMap;
use std::io;
use std::os::fd::RawFd;
use std::os::unix::process::{CommandExt, ExitStatusExt};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, ExitStatus, Stdio};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock};
use std::time::{Duration, Instant};

use keitora_core::locks::lock;

use super::process::{self, Descendant, ExitWatch, Expect};
use crate::server::isolation::{CpuSample, ExitWaiter, IsolationError, ProcessId, ServerProcess};

/// How long a child that was just killed may take to be reaped.
const REAP: Duration = Duration::from_secs(5);

fn spawn_error(e: io::Error) -> IsolationError {
    IsolationError::Spawn(e.to_string())
}

/// Send the server's output to its log files; it reads nothing.
fn set_logs(cmd: &mut Command, log_dir: &Path) -> Result<(), IsolationError> {
    let file = |name: &str| std::fs::File::create(log_dir.join(name)).map_err(spawn_error);
    cmd.stdin(Stdio::null())
        .stdout(file("server-stdout.log")?)
        .stderr(file("server-stderr.log")?);
    Ok(())
}

// ---- descriptors ------------------------------------------------------------

/// One open descriptor, as the system lists them (`proc_fdinfo`).
#[repr(C)]
#[derive(Clone, Copy)]
struct FdInfo {
    fd: i32,
    kind: u32,
}

/// Room for a list of open descriptors, made before a fork and filled after it.
struct FdList(Vec<FdInfo>);

impl FdList {
    fn new() -> FdList {
        FdList(vec![FdInfo { fd: -1, kind: 0 }; 4096])
    }

    /// Call `f` for every descriptor this process has open. Safe between fork and exec.
    fn each(&mut self, mut f: impl FnMut(RawFd)) {
        let bytes = std::mem::size_of_val(self.0.as_slice()) as libc::c_int;
        // SAFETY: the buffer is `bytes` long; a plain system call.
        let n = unsafe {
            libc::proc_pidinfo(
                libc::getpid(),
                libc::PROC_PIDLISTFDS,
                0,
                self.0.as_mut_ptr().cast(),
                bytes,
            )
        };
        if n > 0 && n < bytes {
            let count = n as usize / std::mem::size_of::<FdInfo>();
            for info in &self.0[..count] {
                f(info.fd);
            }
        } else {
            // No list, or more than it holds: every number there may be.
            // SAFETY: takes nothing and can't fail.
            for fd in 0..unsafe { libc::getdtablesize() } {
                f(fd);
            }
        }
    }

    /// No descriptor from 3 up is passed on to the program.
    fn close_on_exec(&mut self) {
        self.each(|fd| {
            if fd >= 3 {
                // SAFETY: setting a flag on a descriptor number; a closed one only fails.
                unsafe { libc::fcntl(fd, libc::F_SETFD, libc::FD_CLOEXEC) };
            }
        });
    }
}

// ---- detached ---------------------------------------------------------------

/// A detached server this process started, until it is reaped.
type Slot = Arc<Mutex<Option<Child>>>;

/// The detached servers not reaped yet, by PID.
fn slots() -> &'static Mutex<HashMap<u32, Slot>> {
    static SLOTS: OnceLock<Mutex<HashMap<u32, Slot>>> = OnceLock::new();
    SLOTS.get_or_init(Mutex::default)
}

/// Start `cmd` as a server that outlives this process. Gives its PID.
pub fn detached(mut cmd: Command, log_dir: &Path) -> Result<u32, IsolationError> {
    set_logs(&mut cmd, log_dir)?;
    let mut fds = FdList::new();
    // SAFETY: only calls that are safe between fork and exec (see `FdList`).
    unsafe {
        cmd.pre_exec(move || {
            if libc::setsid() == -1 {
                return Err(io::Error::last_os_error());
            }
            fds.close_on_exec();
            Ok(())
        });
    }
    let child = cmd.spawn().map_err(spawn_error)?;
    let pid = child.id();
    let slot: Slot = Arc::new(Mutex::new(Some(child)));
    lock(slots()).insert(pid, Arc::clone(&slot));
    let reaper = Arc::clone(&slot);
    let spawned = std::thread::Builder::new()
        .name("keitora-server-reap".into())
        .spawn(move || {
            wait_unreaped(pid);
            // With the slot held, a kill under way has finished.
            let child = lock(&reaper).take();
            if let Some(mut child) = child {
                let _ = child.wait();
            }
            lock(slots()).remove(&pid);
        });
    if let Err(e) = spawned {
        lock(slots()).remove(&pid);
        if let Some(mut child) = lock(&slot).take() {
            // Our own child, not reaped by anyone else.
            let _ = child.kill();
            let _ = child.wait();
        }
        return Err(spawn_error(e));
    }
    Ok(pid)
}

/// Block until our child `pid` has exited, leaving it to be reaped.
fn wait_unreaped(pid: u32) {
    loop {
        // SAFETY: an all-zero siginfo is valid plain data, and a valid out-pointer.
        let r = unsafe {
            let mut info: libc::siginfo_t = std::mem::zeroed();
            libc::waitid(libc::P_PID, pid, &mut info, libc::WEXITED | libc::WNOWAIT)
        };
        if r == 0 || io::Error::last_os_error().kind() != io::ErrorKind::Interrupted {
            return;
        }
    }
}

/// End the process `id` ([`process::kill`]). A detached server this process started is not
/// reaped meanwhile, so its PID stays its own.
pub fn end(id: ProcessId, expect: Expect<'_>) -> io::Result<()> {
    let slot = lock(slots()).get(&id.pid).map(Arc::clone);
    let _held: Option<MutexGuard<'_, Option<Child>>> = slot.as_ref().map(|s| lock(s));
    process::kill(id, expect)
}

// ---- kill-on-close ----------------------------------------------------------

/// Start `cmd` as a server that ends with this process.
pub fn kill_on_close(
    mut cmd: Command,
    log_dir: &Path,
) -> Result<Box<dyn ServerProcess>, IsolationError> {
    let image = process::kernel_path(Path::new(cmd.get_program())).map_err(spawn_error)?;
    set_logs(&mut cmd, log_dir)?;
    let launcher = std::process::id() as libc::pid_t;
    let mut fds = FdList::new();
    // SAFETY: only calls that are safe between fork and exec (see `start_watcher`).
    unsafe {
        cmd.pre_exec(move || {
            if libc::setpgid(0, 0) == -1 {
                return Err(io::Error::last_os_error());
            }
            start_watcher(launcher, &mut fds)?;
            fds.close_on_exec();
            Ok(())
        });
    }
    let mut child = cmd.spawn().map_err(spawn_error)?;
    let pid = child.id();
    let start_time = process::facts(pid).map_or(0, |f| f.start_time);
    if start_time == 0 {
        // It could never be told from another process later. Our own child, not reaped.
        let _ = child.kill();
        let _ = child.wait();
        return Err(IsolationError::Spawn(format!(
            "{pid} ended at once or can't be read"
        )));
    }
    Ok(Box::new(MacGroup {
        id: ProcessId { pid, start_time },
        image,
        child: Arc::new(Mutex::new(child)),
        recorded: Mutex::default(),
    }))
}

/// Make the watcher of this process (the server to be), and wait until it watches. Runs
/// between fork and exec.
///
/// # Safety
/// Only in a forked child that is about to run another program.
unsafe fn start_watcher(launcher: libc::pid_t, fds: &mut FdList) -> io::Result<()> {
    let server = libc::getpid();
    let mut ends = [-1 as RawFd; 2];
    if libc::pipe(ends.as_mut_ptr()) == -1 {
        return Err(io::Error::last_os_error());
    }
    let [read_end, write_end] = ends;
    match libc::fork() {
        -1 => return Err(io::Error::last_os_error()),
        0 => match libc::fork() {
            // The middle process only makes the watcher nobody's child.
            -1 => libc::_exit(1),
            0 => watch(launcher, server, write_end, fds),
            _ => libc::_exit(0),
        },
        middle => {
            let mut status = 0;
            while libc::waitpid(middle, &mut status, 0) == -1 {
                if *libc::__error() != libc::EINTR {
                    return Err(io::Error::last_os_error());
                }
            }
        }
    }
    libc::close(write_end);
    let mut byte = 0u8;
    let got = loop {
        let n = libc::read(read_end, (&raw mut byte).cast(), 1);
        if n != -1 || *libc::__error() != libc::EINTR {
            break n;
        }
    };
    libc::close(read_end);
    // Nothing said it watches; or the launcher went before the watch on it began, and its
    // PID may be another process's by now.
    if got != 1 || libc::getppid() != launcher {
        return Err(io::Error::from_raw_os_error(libc::ESRCH));
    }
    Ok(())
}

/// The watcher: ends the server when the launcher goes first, and itself when the server
/// does. Never returns.
///
/// # Safety
/// Only in a forked child of its own.
unsafe fn watch(
    launcher: libc::pid_t,
    server: libc::pid_t,
    write_end: RawFd,
    fds: &mut FdList,
) -> ! {
    libc::setsid();
    // The launcher's spawn waits on a pipe this process would otherwise keep open.
    fds.each(|fd| {
        if fd != write_end {
            libc::close(fd);
        }
    });
    let queue = libc::kqueue();
    if queue == -1 {
        libc::_exit(1);
    }
    let add = |pid: libc::pid_t| -> i32 {
        let change = libc::kevent {
            ident: pid as libc::uintptr_t,
            filter: libc::EVFILT_PROC,
            flags: libc::EV_ADD,
            fflags: libc::NOTE_EXIT,
            data: 0,
            udata: std::ptr::null_mut(),
        };
        match libc::kevent(queue, &change, 1, std::ptr::null_mut(), 0, std::ptr::null()) {
            -1 => *libc::__error(),
            _ => 0,
        }
    };
    if add(server) != 0 {
        libc::_exit(0);
    }
    let mut launcher_ended = match add(launcher) {
        0 => false,
        libc::ESRCH => true,
        _ => libc::_exit(1),
    };
    let byte = 1u8;
    if libc::write(write_end, (&raw const byte).cast(), 1) != 1 {
        libc::_exit(1);
    }
    libc::close(write_end);
    let now = libc::timespec {
        tv_sec: 0,
        tv_nsec: 0,
    };
    loop {
        let mut events: [libc::kevent; 2] = std::mem::zeroed();
        let limit = if launcher_ended {
            &raw const now
        } else {
            std::ptr::null()
        };
        let n = libc::kevent(queue, std::ptr::null(), 0, events.as_mut_ptr(), 2, limit);
        if n == -1 {
            if *libc::__error() == libc::EINTR {
                continue;
            }
            // It can't be told whether the server ended: nothing is killed.
            libc::_exit(1);
        }
        if n == 0 && launcher_ended {
            // The server has not ended, and it has been watched since before it ran.
            if server > 1 {
                libc::kill(server, libc::SIGKILL);
            }
            libc::_exit(0);
        }
        for e in events.iter().take(n as usize) {
            if e.ident == server as libc::uintptr_t {
                libc::_exit(0);
            }
            if e.ident == launcher as libc::uintptr_t {
                launcher_ended = true;
            }
        }
    }
}

/// A kill-on-close server and the processes under it. Ended when dropped. See the module doc
/// for what it can't reach.
pub struct MacGroup {
    id: ProcessId,
    /// Its program, as the system spells it.
    image: PathBuf,
    child: Arc<Mutex<Child>>,
    /// Every descendant seen so far.
    recorded: Mutex<Vec<Descendant>>,
}

/// An exit as one number: its code, or 128 and the signal that ended it.
fn exit_code(status: ExitStatus) -> i32 {
    status
        .code()
        .unwrap_or_else(|| 128 + status.signal().unwrap_or(0))
}

/// Wait up to `limit` for `child` to be reaped.
fn reap(child: &Mutex<Child>, limit: Duration) -> io::Result<Option<i32>> {
    let until = Instant::now() + limit;
    loop {
        if let Some(status) = lock(child).try_wait()? {
            return Ok(Some(exit_code(status)));
        }
        if Instant::now() >= until {
            return Ok(None);
        }
        std::thread::sleep(Duration::from_millis(5));
    }
}

impl MacGroup {
    /// Record the server's descendants as they are now; gives those that still run.
    fn record(&self) -> Vec<Descendant> {
        let mut recorded = lock(&self.recorded);
        for d in process::descendants(self.id.pid) {
            if !recorded.iter().any(|r| r.id == d.id) {
                recorded.push(d);
            }
        }
        recorded
            .iter()
            .filter(|d| process::facts(d.id.pid).is_some_and(|f| f.start_time == d.id.start_time))
            .copied()
            .collect()
    }
}

impl ServerProcess for MacGroup {
    fn pid(&self) -> u32 {
        self.id.pid
    }

    fn exit_waiter(&self) -> io::Result<ExitWaiter> {
        let child = Arc::clone(&self.child);
        if let Some(status) = lock(&child).try_wait()? {
            return Ok(Box::new(move || Some(exit_code(status))));
        }
        let watch = ExitWatch::on(self.id.pid)?;
        Ok(Box::new(move || {
            let _ = watch.ended(None);
            reap(&child, REAP).ok().flatten()
        }))
    }

    fn try_wait(&mut self) -> io::Result<Option<i32>> {
        Ok(lock(&self.child).try_wait()?.map(exit_code))
    }

    fn wait_exit(&mut self, timeout: Duration) -> io::Result<Option<i32>> {
        reap(&self.child, timeout)
    }

    fn terminate_job(&mut self) -> io::Result<()> {
        let under = self.record();
        let ended = if self.try_wait()?.is_some() {
            Ok(())
        } else {
            // Not reaped while it is checked and ended, so its PID stays its own.
            let held = lock(&self.child);
            let r = process::kill(self.id, Expect::Program(&self.image));
            drop(held);
            match reap(&self.child, if r.is_ok() { REAP } else { Duration::ZERO })? {
                Some(_) => Ok(()),
                None => {
                    r.and_then(|()| Err(io::Error::other(format!("{} still runs", self.id.pid))))
                }
            }
        };
        for d in under {
            let _ = process::kill(d.id, Expect::Descendant);
        }
        ended
    }

    fn job_pids(&self) -> io::Result<Vec<u32>> {
        let under = self.record();
        let runs = lock(&self.child).try_wait()?.is_none();
        Ok(runs
            .then_some(self.id.pid)
            .into_iter()
            .chain(under.iter().map(|d| d.id.pid))
            .collect())
    }

    fn cpu(&self) -> io::Result<CpuSample> {
        Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "no CPU times of a whole group here",
        ))
    }
}

impl Drop for MacGroup {
    fn drop(&mut self) {
        let _ = self.terminate_job();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::server::mac::tests::{copied_program, dir};
    use crate::test_util::{eventually, wait_until};
    use std::io::{BufRead, BufReader, Write};
    use std::process::ChildStdin;

    /// What a child process of these tests does; unset, the probe does nothing.
    const ROLE: &str = "KEITORA_TEST_SPAWN_ROLE";
    /// Where a launcher child keeps the server's logs.
    const LOGS: &str = "KEITORA_TEST_SPAWN_LOGS";
    const CAP: Duration = Duration::from_secs(10);
    const EVERY: Duration = Duration::from_millis(10);

    fn probe(exe: &Path, role: &str) -> Command {
        let mut cmd = Command::new(exe);
        cmd.args([
            "server::mac::spawn::tests::child_probe",
            "--exact",
            "--ignored",
            "--nocapture",
            "--test-threads=1",
        ])
        .env(ROLE, role);
        cmd
    }

    fn this_program() -> PathBuf {
        std::env::current_exe().unwrap()
    }

    /// Run in a child process. A server role lives at most a minute, whatever happens.
    #[test]
    #[ignore = "run in a child process by the Mac spawn tests"]
    #[allow(clippy::disallowed_methods)] // a test child reads its own switches
    fn child_probe() {
        let Ok(role) = std::env::var(ROLE) else {
            return;
        };
        // SAFETY: plain calls that can't fail here.
        let (pid, sid, group) = unsafe { (libc::getpid(), libc::getsid(0), libc::getpgid(0)) };
        match role.as_str() {
            "server" => {
                // SAFETY: asking for a flag of a number; a closed one only fails.
                let open = (50..60)
                    .filter(|fd| unsafe { libc::fcntl(*fd, libc::F_GETFD) } != -1)
                    .count();
                println!("server {} {} {open}", sid == pid, group == pid);
                std::thread::sleep(Duration::from_secs(60));
            }
            "quick" => {}
            "with-grandchild" => {
                let mut cmd = probe(&this_program(), "server");
                // SAFETY: one call that is safe between fork and exec.
                unsafe {
                    cmd.pre_exec(|| {
                        libc::setsid();
                        Ok(())
                    });
                }
                let mut kid = cmd.stdin(Stdio::null()).spawn().unwrap();
                println!("grandchild {}", kid.id());
                let _ = kid.wait();
                std::thread::sleep(Duration::from_secs(60));
            }
            "launch-detached" | "launch-kill-on-close" => {
                let logs = PathBuf::from(std::env::var_os(LOGS).unwrap());
                // The server runs the original program; only the launcher is a copy.
                let exe = PathBuf::from(std::env::var_os("KEITORA_TEST_SPAWN_EXE").unwrap());
                let cmd = probe(&exe, "server");
                let mut group = None;
                let pid = if role == "launch-detached" {
                    detached(cmd, &logs).unwrap()
                } else {
                    let g = kill_on_close(cmd, &logs).unwrap();
                    let pid = g.pid();
                    group = Some(g);
                    pid
                };
                println!("server-pid {pid}");
                // Until the test lets go, or ends.
                let mut line = String::new();
                let _ = std::io::stdin().read_line(&mut line);
                if line == "end\n" {
                    // The server ends, and is reaped, while this launcher stays.
                    group.as_mut().unwrap().terminate_job().unwrap();
                    line.clear();
                    let _ = std::io::stdin().read_line(&mut line);
                }
                // Gone as a crash goes: no drop runs.
                // SAFETY: ends this process.
                unsafe { libc::_exit(0) };
            }
            other => panic!("unknown role {other}"),
        }
    }

    fn id_of(pid: u32) -> ProcessId {
        ProcessId {
            pid,
            start_time: process::facts(pid).expect("it runs").start_time,
        }
    }

    /// Ends the server it names when dropped, if it is still that server.
    struct Ends(ProcessId);

    impl Drop for Ends {
        fn drop(&mut self) {
            let program = process::kernel_path(&this_program()).unwrap();
            let _ = end(self.0, Expect::Program(&program));
        }
    }

    fn gone(id: ProcessId) -> bool {
        process::facts(id.pid).is_none_or(|f| f.start_time != 0 && f.start_time != id.start_time)
    }

    /// The server's line in its log, once there.
    fn logged(logs: &Path, first: &str) -> Vec<String> {
        let mut line = None;
        wait_until("the child's line", CAP, EVERY, || {
            let text = std::fs::read_to_string(logs.join("server-stdout.log")).unwrap_or_default();
            // libtest prints its own words before it on the same line.
            line = text.lines().find_map(|l| {
                let at = l.find(&format!("{first} "))?;
                Some(l[at..].to_string())
            });
            line.is_some()
        });
        line.unwrap()
            .split_whitespace()
            .skip(1)
            .map(str::to_string)
            .collect()
    }

    /// A descriptor a careless spawn would pass on, from 50 up.
    fn leaky() -> RawFd {
        use std::os::fd::AsRawFd;
        let f = std::fs::File::open("/dev/null").unwrap();
        // SAFETY: the descriptor is open; the copy has no close-on-exec flag.
        let fd = unsafe { libc::fcntl(f.as_raw_fd(), libc::F_DUPFD, 50) };
        assert!(fd >= 50);
        fd
    }

    #[test]
    fn a_detached_server_leads_its_own_session_and_is_reaped() {
        let tmp = dir();
        let fd = leaky();
        let at = Instant::now();
        let pid = detached(probe(&this_program(), "server"), tmp.path()).unwrap();
        assert!(at.elapsed() < Duration::from_secs(5), "{:?}", at.elapsed());
        // SAFETY: the descriptor this test made.
        unsafe { libc::close(fd) };
        let id = id_of(pid);
        let ends = Ends(id);
        assert_eq!(logged(tmp.path(), "server"), ["true", "true", "0"]);
        let wait = process::exit_waiter(id).unwrap();
        assert!(lock(slots()).contains_key(&pid));
        drop(ends);
        assert_eq!(wait(), None);
        wait_until("the server is reaped", CAP, EVERY, || {
            !lock(slots()).contains_key(&pid) && gone(id)
        });
        assert!(!process::has_exited_child(pid as libc::pid_t));
    }

    #[test]
    fn a_detached_server_that_ends_by_itself_is_reaped() {
        let tmp = dir();
        let pid = detached(probe(&this_program(), "quick"), tmp.path()).unwrap();
        wait_until("the server is reaped", CAP, EVERY, || {
            !lock(slots()).contains_key(&pid)
        });
        assert!(!process::has_exited_child(pid as libc::pid_t));
    }

    #[test]
    fn a_program_that_is_not_there_starts_nothing() {
        let tmp = dir();
        let missing = tmp.path().join("missing");
        assert!(detached(probe(&missing, "server"), tmp.path()).is_err());
        assert!(kill_on_close(probe(&missing, "server"), tmp.path()).is_err());
        assert!(detached(probe(&this_program(), "quick"), &missing).is_err());
    }

    #[test]
    fn a_kill_on_close_server_leads_a_group_and_no_session() {
        let tmp = dir();
        let fd = leaky();
        let at = Instant::now();
        let mut g = kill_on_close(probe(&this_program(), "server"), tmp.path()).unwrap();
        assert!(at.elapsed() < Duration::from_secs(5), "{:?}", at.elapsed());
        // SAFETY: the descriptor this test made.
        unsafe { libc::close(fd) };
        assert_eq!(logged(tmp.path(), "server"), ["false", "true", "0"]);
        let id = id_of(g.pid());
        assert_eq!(g.try_wait().unwrap(), None);
        assert_eq!(g.wait_exit(Duration::from_millis(20)).unwrap(), None);
        assert_eq!(g.job_pids().unwrap(), [id.pid]);
        assert_eq!(g.cpu().unwrap_err().kind(), io::ErrorKind::Unsupported);
        let wait = g.exit_waiter().unwrap();
        g.terminate_job().unwrap();
        assert_eq!(wait(), Some(128 + libc::SIGKILL));
        assert!(gone(id));
        assert!(g.job_pids().unwrap().is_empty());
        // Again: nothing left to end.
        g.terminate_job().unwrap();
    }

    #[test]
    fn a_dropped_group_ends_its_server() {
        let tmp = dir();
        let g = kill_on_close(probe(&this_program(), "server"), tmp.path()).unwrap();
        let id = id_of(g.pid());
        drop(g);
        assert!(gone(id));
    }

    #[test]
    fn an_ended_group_takes_a_grandchild_in_a_session_of_its_own() {
        let tmp = dir();
        let mut g = kill_on_close(probe(&this_program(), "with-grandchild"), tmp.path()).unwrap();
        let server = id_of(g.pid());
        let pid: u32 = logged(tmp.path(), "grandchild")[0].parse().unwrap();
        let grandchild = id_of(pid);
        let _ends = Ends(grandchild);
        assert!(g.job_pids().unwrap().contains(&pid));
        g.terminate_job().unwrap();
        assert!(gone(server));
        assert!(eventually(CAP, EVERY, || gone(grandchild)));
        assert!(eventually(CAP, EVERY, || g.job_pids().unwrap().is_empty()));
    }

    /// A launcher in a process of its own, running a copy of this program so that its
    /// watcher can be told from everything else. Ended when dropped.
    struct Launcher {
        child: Child,
        stdin: Option<ChildStdin>,
        exe: PathBuf,
        server: ProcessId,
    }

    impl Launcher {
        fn start(tmp: &Path, role: &str) -> Launcher {
            let exe = copied_program(tmp, "launcher");
            let mut child = probe(&exe, role)
                .env(LOGS, tmp)
                .env("KEITORA_TEST_SPAWN_EXE", this_program())
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .spawn()
                .unwrap();
            let out = child.stdout.take().unwrap();
            let pid = BufReader::new(out)
                .lines()
                .map_while(Result::ok)
                .find_map(|l| {
                    let at = l.find("server-pid ")?;
                    l[at + "server-pid ".len()..].trim().parse().ok()
                })
                .expect("the launcher started a server");
            let stdin = child.stdin.take();
            Launcher {
                child,
                stdin,
                exe: process::kernel_path(&exe).unwrap(),
                server: id_of(pid),
            }
        }

        /// The launcher's watcher: an orphan that runs the launcher's program.
        fn watcher(&self) -> Option<u32> {
            process::orphan_running(&self.exe)
        }

        fn say(&mut self, line: &str) {
            let stdin = self.stdin.as_mut().unwrap();
            stdin.write_all(line.as_bytes()).unwrap();
            stdin.flush().unwrap();
        }

        /// Ended as a crash would end it.
        fn crash(&mut self) {
            // Our own child, not reaped yet.
            self.child.kill().unwrap();
            self.child.wait().unwrap();
        }
    }

    impl Drop for Launcher {
        fn drop(&mut self) {
            let _ = self.child.kill();
            let _ = self.child.wait();
            drop(Ends(self.server));
        }
    }

    #[test]
    fn a_detached_server_outlives_its_launcher() {
        let tmp = dir();
        let mut l = Launcher::start(tmp.path(), "launch-detached");
        drop(l.stdin.take());
        l.child.wait().unwrap();
        std::thread::sleep(Duration::from_millis(300));
        let f = process::facts(l.server.pid).expect("it still runs");
        assert_eq!(f.start_time, l.server.start_time);
        assert_eq!(l.watcher(), None, "a detached server has no watcher");
    }

    #[test]
    fn a_killed_launcher_takes_its_kill_on_close_server_with_it() {
        let tmp = dir();
        let mut l = Launcher::start(tmp.path(), "launch-kill-on-close");
        assert!(l.watcher().is_some());
        assert!(!gone(l.server));
        l.crash();
        assert!(
            eventually(Duration::from_secs(5), EVERY, || gone(l.server)),
            "the server outlived its launcher"
        );
        assert!(eventually(CAP, EVERY, || l.watcher().is_none()));
    }

    #[test]
    fn a_server_that_ends_first_lets_its_watcher_go() {
        let tmp = dir();
        let mut l = Launcher::start(tmp.path(), "launch-kill-on-close");
        assert!(l.watcher().is_some());
        l.say("end\n");
        assert!(eventually(CAP, EVERY, || gone(l.server)));
        assert!(
            eventually(CAP, EVERY, || l.watcher().is_none()),
            "the watcher stayed"
        );
        assert!(l.child.try_wait().unwrap().is_none(), "the launcher stays");
    }
}
