//! The OS side of a herdr server this process starts: the typed errors, the process,
//! pipe and Job seam ([`IsolationOs`], [`ServerProcess`]), the suspended spawn into a
//! kill-on-close Job ([`spawn_suspended_in_job`]), and the pure rules (pipe and socket
//! names, markers, the status, [`server_command`]). The perf fork's guards live in the
//! harness; the home's server uses the rest.
//!
//! Every OS call goes through [`IsolationOs`], so the tests never touch a real
//! process, pipe or file outside a fake.

use std::ffi::OsString;
use std::fmt;
use std::io;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::Duration;

use serde_json::Value;

use crate::server::herdr::{configure_command, is_under, normalize_path, HerdrEnv, HerdrError};

/// herdr variables that may be set on the isolated **server** (never on a CLI
/// call): render counters, logging and the ConPTY choice.
pub const SERVER_HERDR_VARS: &[&str] = &["HERDR_RENDER_PROF", "HERDR_LOG", "HERDR_WINDOWS_CONPTY"];

/// The prefix of the perf switches, also server-only.
pub use crate::server::herdr::PERF_VAR_PREFIX;

/// The image name a live herdr server must have (and a stock isolated one).
pub const HERDR_IMAGE: &str = "herdr.exe";

/// The keitora-herdr fork's image name. An **isolated** server may run it;
/// the live server never passes as one ([`is_herdr_image`] stays strict).
pub const FORK_IMAGE: &str = "keitora-herdr.exe";

/// The fork's config dir name under `XDG_CONFIG_HOME` (release builds): an
/// isolated fork keeps its sockets where `HERDR_SOCKET_PATH` puts them, under
/// `config\herdr`, but writes its log and session file here.
pub const FORK_APP_DIR: &str = "keitora-herdr";

/// 100 ns intervals between 1601-01-01 and 1970-01-01.
pub(crate) const FILETIME_UNIX_EPOCH: u64 = 116_444_736_000_000_000;

/// `ft` (a `FILETIME`) as nanoseconds since the Unix epoch.
pub(crate) fn filetime_unix_nanos(ft: u64) -> u128 {
    u128::from(ft.saturating_sub(FILETIME_UNIX_EPOCH)) * 100
}

// ---- errors -----------------------------------------------------------------

/// Why an isolated run cannot go on. Any of these abandons every isolated run.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum IsolationError {
    /// A guard refused the configuration before anything ran.
    Refused(String),
    /// The live server's identity could not be established.
    Live(String),
    /// The live server is not the one recorded at the start.
    LiveChanged(Vec<String>),
    /// The shared-state snapshot could not be taken.
    Snapshot(String),
    /// Live state the isolated run must not touch changed.
    SharedStateChanged(Vec<String>),
    /// The isolated server shows no sign of writing into its own home.
    Evidence(String),
    /// Something of the isolated server's turned up in the live config dir.
    Leak(Vec<String>),
    /// An isolated pipe name is in use (or could not be probed).
    Pipe { name: String, probe: PipeProbe },
    /// The isolated home is not fresh, or could not be prepared.
    Home(String),
    /// A server already answers on the isolated home.
    AlreadyRunning(String),
    /// `herdr server` could not be spawned.
    Spawn(String),
    /// The child could not be put in its Job; it was killed by handle.
    JobAssign(String),
    /// The isolated server exited.
    ChildExited(Option<i32>),
    /// The isolated markers are missing, malformed or not the child's.
    Marker(String),
    /// A post-start check failed.
    Verify(String),
    /// A herdr call failed.
    Herdr(HerdrError),
    /// A check failed after start; the server was torn down. `teardown`
    /// lists any problem the teardown itself hit.
    Aborted {
        cause: Box<IsolationError>,
        teardown: Vec<String>,
    },
    /// Teardown could not confirm a clean end.
    Teardown(Vec<String>),
}

impl fmt::Display for IsolationError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            IsolationError::Refused(m) => write!(f, "isolation refused: {m}"),
            IsolationError::Live(m) => write!(f, "live server: {m}"),
            IsolationError::LiveChanged(d) => write!(f, "live server changed: {}", d.join("; ")),
            IsolationError::Snapshot(m) => write!(f, "shared-state snapshot: {m}"),
            IsolationError::SharedStateChanged(d) => {
                write!(f, "shared state changed: {}", d.join("; "))
            }
            IsolationError::Evidence(m) => write!(f, "isolated home evidence: {m}"),
            IsolationError::Leak(d) => write!(f, "isolated trace in live config: {}", d.join("; ")),
            IsolationError::Pipe { name, probe } => write!(f, "pipe {name}: {probe:?}"),
            IsolationError::Home(m) => write!(f, "isolated home: {m}"),
            IsolationError::AlreadyRunning(m) => write!(f, "isolated server already running: {m}"),
            IsolationError::Spawn(m) => write!(f, "isolated server spawn: {m}"),
            IsolationError::JobAssign(m) => write!(f, "isolated job assignment: {m}"),
            IsolationError::ChildExited(c) => write!(f, "isolated server exited ({c:?})"),
            IsolationError::Marker(m) => write!(f, "isolated marker: {m}"),
            IsolationError::Verify(m) => write!(f, "isolated verify: {m}"),
            IsolationError::Herdr(e) => write!(f, "{e}"),
            IsolationError::Aborted { cause, teardown } => {
                write!(f, "aborted: {cause}")?;
                if !teardown.is_empty() {
                    write!(f, " (teardown: {})", teardown.join("; "))?;
                }
                Ok(())
            }
            IsolationError::Teardown(issues) => write!(f, "teardown: {}", issues.join("; ")),
        }
    }
}

impl std::error::Error for IsolationError {}

// ---- OS seam ----------------------------------------------------------------

/// What a probe of an endpoint said: a pipe name on Windows (`WaitNamedPipeW(name, 1)`), a
/// socket on a Mac.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EndpointProbe {
    /// Nothing listens there (Windows: `ERROR_FILE_NOT_FOUND`).
    Absent,
    /// Something does (Windows: an instance exists, available or busy:
    /// `ERROR_SEM_TIMEOUT`).
    Present,
    /// Doubt: any other error code.
    Other(u32),
}

/// [`EndpointProbe`] under the name the Windows protocol uses.
pub type PipeProbe = EndpointProbe;

/// One process, as the system reports it (Windows: read with
/// `PROCESS_QUERY_LIMITED_INFORMATION`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProcessFacts {
    /// Still running (Windows: `GetExitCodeProcess` says `STILL_ACTIVE`).
    pub alive: bool,
    /// The program's full path; empty when it runs but its path can't be read.
    pub image: String,
    /// When it started, in the system's own unit: a `FILETIME` in 100 ns units on Windows,
    /// microseconds since 1970 on a Mac. Never compared across systems.
    pub start_time: u64,
    /// The user it runs as, where the system says (`None` on Windows).
    pub uid: Option<u32>,
}

/// One process for as long as it runs: its PID, and when it started, so a PID that now
/// belongs to another process never passes as it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ProcessId {
    pub pid: u32,
    /// In the unit of [`ProcessFacts::start_time`].
    pub start_time: u64,
}

/// What is at the other end of an endpoint.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Peer {
    pub pid: u32,
    /// The user it runs as (`None` on Windows).
    pub uid: Option<u32>,
}

/// One directory entry, read without following links.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EntryFacts {
    pub name: String,
    /// A real directory (a link or junction to one is not).
    pub is_dir: bool,
    /// Modified time, nanoseconds since the Unix epoch.
    pub mtime_ns: Option<u128>,
    /// Size in bytes, for files.
    pub len: Option<u64>,
}

/// What one process snapshot shows.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ProcessTable {
    /// Every process as `(pid, parent pid)`.
    pub parents: Vec<(u32, u32)>,
    /// The PIDs running the image asked for.
    pub image_pids: Vec<u32>,
}

/// Whether a directory exists and has anything in it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DirState {
    Missing,
    Empty,
    NonEmpty,
}

/// Blocks until the server has exited, then gives its exit code (if known).
pub type ExitWaiter = Box<dyn FnOnce() -> Option<i32> + Send>;

/// The isolated server, as the OS sees it.
pub trait ServerProcess: Send {
    fn pid(&self) -> u32;
    /// Something to block on, on another thread, until the server exits: its
    /// own handle to the process, so nothing here is held while it waits.
    fn exit_waiter(&self) -> io::Result<ExitWaiter>;
    /// `None` while running, else the exit code.
    fn try_wait(&mut self) -> io::Result<Option<i32>>;
    /// Wait up to `timeout` for the server to exit; `None` if it still runs.
    fn wait_exit(&mut self, timeout: Duration) -> io::Result<Option<i32>>;
    /// `TerminateJobObject` on the server's own Job.
    fn terminate_job(&mut self) -> io::Result<()>;
    /// The PIDs still in the Job (`JobObjectBasicProcessIdList`).
    fn job_pids(&self) -> io::Result<Vec<u32>>;
    /// CPU time used so far by the server process and by its whole Job.
    fn cpu(&self) -> io::Result<CpuSample>;
}

/// CPU time (user plus kernel), in 100 ns units.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct CpuSample {
    /// The server process alone (`GetProcessTimes`).
    pub process: u64,
    /// Every process the Job ever held, the ConPTY hosts and shells included
    /// (`JobObjectBasicAccountingInformation`).
    pub job: u64,
}

impl CpuSample {
    /// The CPU used between `self` and a later sample, in milliseconds:
    /// `(process, job)`.
    pub fn ms_until(&self, later: &CpuSample) -> (f64, f64) {
        let ms = |a: u64, b: u64| b.saturating_sub(a) as f64 / 10_000.0;
        (ms(self.process, later.process), ms(self.job, later.job))
    }
}

/// Every OS call the isolated protocol makes. Tests replace it.
pub trait IsolationOs: Send + Sync {
    /// A plain read (markers).
    fn read_file(&self, path: &Path) -> io::Result<String>;
    /// Create the parent dirs and write `path` (only ever under the isolated home).
    fn write_file(&self, path: &Path, contents: &str) -> io::Result<()>;
    fn create_dir_all(&self, path: &Path) -> io::Result<()>;
    fn dir_state(&self, path: &Path) -> io::Result<DirState>;
    /// A directory's entries; `NotFound` when it is missing.
    fn list_dir(&self, path: &Path) -> io::Result<Vec<EntryFacts>>;
    /// `None` when the process cannot be opened (gone, or not ours to read).
    fn process(&self, pid: u32) -> Option<ProcessFacts>;
    /// `WaitNamedPipeW(name, 1)`; never opens the pipe.
    fn pipe_probe(&self, name: &str) -> PipeProbe;
    /// One process snapshot: every process's parent, and every PID whose
    /// image path, normalised, equals `image_norm` (never this process).
    fn processes(&self, image_norm: &str) -> ProcessTable;
    /// Kill `pid`, after re-checking on the same handle that its image is
    /// still `image_norm`.
    fn kill_pid(&self, pid: u32, image_norm: &str) -> io::Result<()>;
    /// Spawn `cmd` (stdout and stderr to files in `log_dir`) in a fresh
    /// kill-on-close Job, through [`spawn_suspended_in_job`]: the child only
    /// runs once it is in the Job. A failed assignment kills the child by
    /// handle and is [`IsolationError::JobAssign`].
    fn spawn_in_job(
        &self,
        cmd: Command,
        log_dir: &Path,
    ) -> Result<Box<dyn ServerProcess>, IsolationError>;
}

/// The steps of starting the server inside its Job, so their order and the
/// abort path are testable: the child is created suspended, assigned to the
/// Job, and only then resumed.
pub trait SuspendedSpawn {
    type Child;
    /// Create the process with its main thread suspended.
    fn spawn_suspended(&mut self) -> io::Result<Self::Child>;
    /// Put it in the Job.
    fn assign_to_job(&mut self, child: &mut Self::Child) -> io::Result<()>;
    /// Let its main thread run.
    fn resume(&mut self, child: &mut Self::Child) -> io::Result<()>;
    /// Kill it by handle (it never ran, or never ran outside the Job).
    fn kill(&mut self, child: Self::Child);
}

/// Spawn suspended, assign to the Job, resume. A child that cannot be
/// assigned (or resumed) is killed before it ever runs a single instruction
/// outside the Job.
pub fn spawn_suspended_in_job<S: SuspendedSpawn>(s: &mut S) -> Result<S::Child, IsolationError> {
    let mut child = s
        .spawn_suspended()
        .map_err(|e| IsolationError::Spawn(e.to_string()))?;
    if let Err(e) = s.assign_to_job(&mut child) {
        s.kill(child);
        return Err(IsolationError::JobAssign(e.to_string()));
    }
    if let Err(e) = s.resume(&mut child) {
        s.kill(child);
        return Err(IsolationError::Spawn(format!("resume: {e}")));
    }
    Ok(child)
}

#[cfg(windows)]
mod live_reads;
#[cfg(target_os = "macos")]
mod mac_reads;
mod rules;
mod target;
#[cfg(windows)]
mod win;

#[cfg(windows)]
pub use live_reads::RealLiveReads;
#[cfg(target_os = "macos")]
pub use mac_reads::RealLiveReads;
pub use rules::*;
pub use target::*;
#[cfg(windows)]
pub use win::{pipe_server_pid, process_exit_waiter, RealOs};

#[cfg(test)]
mod tests;
