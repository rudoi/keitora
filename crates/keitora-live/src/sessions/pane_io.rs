//! Typing into, reading and inspecting the home's session panes.
//!
//! - [`PaneIo`] is the server's pane verbs ([`crate::LiveHost`] implements it over the server's
//!   own ownership-checked calls; tests use the fake host).
//! - [`SessionPanes`] is the worktree panes as the flows see them ([`PaneControl`]): the
//!   only place a worktree session is typed into. A line is typed only into a live binding
//!   (a pane this backend's own server created; the server refuses any other) whose pane
//!   runs the worktree's registry CLI (`claude.exe`, `codex.exe`, ...) as a foreground
//!   process other than the pane's shell: an agent started in the lane's shell
//!   ([`runs_agent_cli`]). A bare shell never takes a line: the text would run there.
//!
//!   Anything else (an empty or missing list, a lookup that fails, another program)
//!   refuses and types nothing. A pasted prompt goes through the server's own agent
//!   prompt, which checks the agent again before anything is sent.
//! - [`HandoffPanes`] types one more line on every live lane:
//!   a live Codex -> Claude transfer's own summary, into the Claude it relaunched.
//! - [`SessionReader`] serves a drive `read` from a session's pane.

use std::collections::BTreeMap;
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError, Weak};
use std::time::{Duration, Instant};

use keitora_core::agent_updates::model::ShellFamily;
use keitora_core::locks::lock;
use keitora_core::session::SessionKey;
use keitora_core::transfer::{PaneControl, PaneError, ResumeRecord};
use keitora_tasks::CliKind;

use super::host::{HostError, HostPane, SessionHost};
use super::map::Binding;
use super::Sessions;
use crate::flows::drive::PaneReader;
use crate::real::State;
use crate::server::agent::Flavor;

/// The most text one line typed into a pane may carry, in bytes, and the most lines a pane
/// read may ask for: the server's own limits.
pub use crate::server::lifecycle::{READ_LINES_MAX as READ_MAX, SEND_TEXT_MAX as SEND_MAX};

/// How long a typed line or a launch holds its program's vetted handle waiting to see the
/// pane run it, and how often it looks.
pub(crate) const SEEN_CAP: Duration = Duration::from_secs(5);
pub(crate) const SEEN_POLL: Duration = Duration::from_millis(100);

/// How long a resumed or continued agent is watched after its pane is seen running it: a
/// pane gone from the server's list within it means the agent exited at once (it found
/// nothing to come back to).
pub(crate) const EARLY_EXIT_WINDOW: Duration = if cfg!(test) {
    Duration::from_millis(200)
} else {
    Duration::from_secs(2)
};

/// How long a resume that lost its lane's claim to another launch waits for that launch to
/// settle before it tries the claim once more: three whole launch steps (each a seen wait
/// and an early-exit watch).
pub(crate) const LOST_CLAIM_WAIT: Duration =
    SEEN_CAP.saturating_add(EARLY_EXIT_WINDOW).saturating_mul(3);

/// A key [`PaneIo::send_keys`] presses.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PaneKey {
    Enter,
    Escape,
    CtrlC,
}

impl PaneKey {
    /// The key as herdr names it.
    pub fn wire(self) -> &'static str {
        match self {
            PaneKey::Enter => "Enter",
            PaneKey::Escape => "Escape",
            PaneKey::CtrlC => "C-c",
        }
    }
}

/// A pane's shell and its foreground processes, as the server reports them.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct PaneProcesses {
    pub shell_pid: Option<u32>,
    /// The foreground processes' pids.
    pub pids: Vec<u32>,
}

/// A running process's image (its executable's path).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProcessImage {
    pub image: String,
}

/// The server's pane verbs, each refused for a pane the server didn't create.
pub trait PaneIo: Send + Sync {
    /// Type `text` (no control character, no leading `-`, at most [`SEND_MAX`] bytes), with
    /// no Enter.
    fn send_text(&self, pane: &HostPane, text: &str) -> Result<(), HostError>;
    fn send_keys(&self, pane: &HostPane, key: PaneKey) -> Result<(), HostError>;
    /// Type one chunk of a bracketed paste ([`paste_chunks`]), or a lone end marker that
    /// closes a paste cut short.
    fn paste_chunk(&self, pane: &HostPane, chunk: &str) -> Result<(), HostError>;
    /// Prompt the agent in the pane with `text` through the server's own agent prompt:
    /// refused unless the agent is idle and the pane's foreground program, bracketed as the
    /// agent asked for (a multi-line prompt refused while it hasn't), then Enter.
    fn agent_prompt(&self, pane: &HostPane, text: &str) -> Result<(), HostError>;
    /// The last `lines` (1 to [`READ_MAX`]) lines of the pane, as plain text.
    fn read(&self, pane: &HostPane, lines: u32) -> Result<String, HostError>;
    fn processes(&self, pane: &HostPane) -> Result<PaneProcesses, HostError>;
    /// The image of a running process; `None` when it isn't running or can't be read.
    fn image_of(&self, pid: u32) -> Option<ProcessImage>;
}

/// The home's server as the sessions see it: its session calls and its pane verbs (the
/// app passes one object as both).
#[derive(Clone)]
pub struct HostParts {
    pub host: Arc<dyn SessionHost>,
    pub io: Arc<dyn PaneIo>,
}

impl HostParts {
    /// One object as both halves.
    pub fn of<T: SessionHost + PaneIo + 'static>(t: Arc<T>) -> HostParts {
        HostParts {
            host: t.clone(),
            io: t,
        }
    }
}

/// The per-CLI program a worktree on `cli` runs from `bin`: `<binary>.exe`, on Unix `<binary>`.
#[cfg(test)]
pub(crate) fn cli_exe(bin: &Path, cli: CliKind) -> std::path::PathBuf {
    bin.join(format!(
        "{}{}",
        cli.spec().binary,
        std::env::consts::EXE_SUFFIX
    ))
}

/// Whether `image` is a shell's program, judged by its file name.
fn is_shell_image(image: &str) -> bool {
    const OTHERS: [&str; 6] = ["csh", "tcsh", "nu", "elvish", "xonsh", "login"];
    let name = image.rsplit(['\\', '/']).next().unwrap_or(image);
    ShellFamily::classify(name).is_some() || OTHERS.contains(&name.to_lowercase().as_str())
}

/// The pids of `procs` that may be the pane's agent, in order, once each: on Windows the
/// foreground pids less the pane's shell. On Unix the agent takes the shell's place (`exec`),
/// keeping its pid, so the shell's pid counts too once its image is known not to be a shell;
/// a foreground pid whose image is a shell never counts. Which applies is `flavor`'s rules.
pub(crate) fn candidate_pids(flavor: Flavor, io: &dyn PaneIo, procs: &PaneProcesses) -> Vec<u32> {
    let shell = procs.shell_pid;
    if flavor == Flavor::Windows {
        return procs
            .pids
            .iter()
            .copied()
            .filter(|&pid| Some(pid) != shell)
            .collect();
    }
    let mut out: Vec<u32> = Vec::new();
    for pid in procs.pids.iter().copied().chain(shell) {
        let image = io.image_of(pid).map(|i| i.image);
        // A program replaced or deleted while it runs (a CLI that updated itself) has none.
        let counts = match image.as_deref() {
            Some(image) if !image.is_empty() => !is_shell_image(image),
            _ => Some(pid) != shell,
        };
        if counts && !out.contains(&pid) {
            out.push(pid);
        }
    }
    out
}

/// Whether one of `procs`' processes that may be the agent runs `exe` (canonical paths
/// compared), by `flavor`'s rules.
fn names_image(flavor: Flavor, io: &dyn PaneIo, procs: &PaneProcesses, exe: &Path) -> bool {
    let pids = match flavor {
        Flavor::Windows => procs.pids.clone(),
        Flavor::Unix => candidate_pids(flavor, io, procs),
    };
    pids.iter().any(|&pid| {
        io.image_of(pid)
            .is_some_and(|i| keitora_tasks::path_key::same_path(Path::new(&i.image), exe))
    })
}

/// Whether `procs` shows a pane running its agent `cli`: the one rule every check of a
/// running agent shares, a launch's own [`seen`] included.
///
/// - A pane launched through a batch shim (`via_shim`, [`is_shim`]): any foreground
///   process besides the pane's shell ([`runs_besides_shell`]). The CLI runs under some
///   interpreter (`node.exe`), never as its own image, so this weaker check can't tell it
///   from another program the shell started.
/// - Any other pane: one of its foreground processes, other than the shell, runs `cli`'s
///   own program (on Unix the shell's own pid too, once the agent took its place), an image whose file name is `<binary>.exe` (or `<binary>` off Windows),
///   case aside, wherever it was installed. The user's own agent CLI isn't a file this
///   build can vet, so the name is the rule; a shell, an interpreter (`node.exe` running a
///   script) or any other program is not the agent.
///
/// An empty list or a failed lookup is `false`. Judged by `flavor`'s rules.
pub(crate) fn runs_agent_cli(
    flavor: Flavor,
    io: &dyn PaneIo,
    procs: &PaneProcesses,
    cli: CliKind,
    via_shim: bool,
) -> bool {
    if via_shim {
        return runs_besides_shell(flavor, io, procs);
    }
    let binary = cli.spec().binary;
    candidate_pids(flavor, io, procs).iter().any(|&pid| {
        io.image_of(pid)
            .is_some_and(|i| image_is_binary(&i.image, binary))
    })
}

/// Whether `image` (a process's executable path) is the program named `binary`.
pub(crate) fn image_is_binary(image: &str, binary: &str) -> bool {
    // A Windows image path, read on any OS (both separators).
    let name = image.rsplit(['\\', '/']).next().unwrap_or(image);
    let stem = match name.len().checked_sub(4) {
        Some(cut) if name.is_char_boundary(cut) && name[cut..].eq_ignore_ascii_case(".exe") => {
            &name[..cut]
        }
        _ => name,
    };
    !binary.is_empty() && stem.eq_ignore_ascii_case(binary)
}

/// What a pane's process list says of an exe.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Seen {
    /// One of them runs the exe.
    Runs,
    /// The list names no process at all (empty, missing, or no answer).
    NoPids,
    /// It names processes, none of them the exe.
    Others,
    /// The server's pane list was read and no longer has the pane.
    Gone,
    /// The launch was told to stop before it looked again.
    Stopped,
}

/// What an early-exit watch saw ([`watch_window`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Watch {
    /// The pane stayed for the whole window.
    Stayed,
    /// The pane left the server's list within it.
    Gone,
    /// The launch was told to stop before it looked again.
    Stopped,
}

/// Whether the server's pane list was read and lacks `pane`; a list that can't be read is
/// unknown (`false`).
pub(crate) fn unlisted(host: &dyn SessionHost, pane: &HostPane) -> bool {
    host.list()
        .is_ok_and(|panes| !panes.iter().any(|p| p.pane_id == pane.pane_id))
}

/// Whether `exe` is a batch shim (`.cmd` or `.bat`), as npm installs an agent CLI. On Unix
/// also a script (`#!`) and a link to a file of another name: neither runs as a process
/// named for the CLI.
pub(crate) fn is_shim(exe: &Path) -> bool {
    let batch = exe
        .extension()
        .is_some_and(|e| e.eq_ignore_ascii_case("cmd") || e.eq_ignore_ascii_case("bat"));
    batch || is_script_or_renamed(exe)
}

#[cfg(unix)]
fn is_script_or_renamed(exe: &Path) -> bool {
    use std::io::Read;
    let mut start = [0u8; 2];
    let script = std::fs::File::open(exe)
        .and_then(|mut f| f.read_exact(&mut start))
        .is_ok_and(|()| &start == b"#!");
    script || std::fs::canonicalize(exe).is_ok_and(|real| real.file_name() != exe.file_name())
}

#[cfg(not(unix))]
fn is_script_or_renamed(_: &Path) -> bool {
    false
}

/// Whether one of `procs`' processes may be the agent ([`candidate_pids`]). With no shell pid
/// none can be told from the shell: `false`.
fn runs_besides_shell(flavor: Flavor, io: &dyn PaneIo, procs: &PaneProcesses) -> bool {
    procs.shell_pid.is_some() && !candidate_pids(flavor, io, procs).is_empty()
}

/// What `pane`'s process list says of `exe`, from one fetch of the list. An `.exe` runs as
/// itself, so its image must be among the processes. A batch shim never runs as itself (a
/// `cmd.exe` runs the batch, which starts the CLI under some interpreter), so it counts as
/// running once any process other than the pane's shell runs: a weaker check, which can't
/// tell the agent from another program the shell started. Judged by `flavor`'s rules.
fn seen(flavor: Flavor, io: &dyn PaneIo, pane: &HostPane, exe: &Path) -> Seen {
    match io.processes(pane) {
        Err(_) => Seen::NoPids,
        Ok(p) if p.pids.is_empty() => Seen::NoPids,
        Ok(p) if is_shim(exe) && runs_besides_shell(flavor, io, &p) => Seen::Runs,
        Ok(p) if names_image(flavor, io, &p, exe) => Seen::Runs,
        Ok(_) => Seen::Others,
    }
}

/// What one fresh pane list said of a waiter's pane ([`Waiter::next`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Listed {
    /// The list was read and has the pane.
    Present,
    /// The list was read and lacks the pane.
    Gone,
    /// The list couldn't be read: unknown, never taken for an exit.
    Unknown,
    /// No fresh list came in time.
    Timeout,
}

/// The poller's shared state, under its one lock.
#[derive(Default)]
struct PollState {
    /// The number the next tick takes.
    next_tick: u64,
    /// Waiters registered and not yet dropped.
    waiters: usize,
    /// The waiters blocked in [`Waiter::next`], by id: the tick each needs, its generation,
    /// and whether it has taken no snapshot yet. A tick runs only while one of them has no
    /// snapshot it accepts.
    wants: BTreeMap<u64, (u64, u64, bool)>,
    /// The id the next waiter takes.
    next_id: u64,
    /// Whether the poller's thread runs.
    running: bool,
    /// When the last tick began: the next one begins [`SEEN_POLL`] after it at the earliest,
    /// unless a waiter that took no snapshot yet has seen no tick begin since it registered
    /// (its first look is read at once, as a launch's own first look was).
    last_start: Option<Instant>,
    /// The last tick's snapshot: its number, the server generation read with it (both taken
    /// before its list was read), and the pane ids it listed (`Err`: unreadable).
    last: Option<(u64, u64, Result<Vec<String>, ()>)>,
    /// The tick whose list is being read: its number and generation.
    in_flight: Option<(u64, u64)>,
}

impl PollState {
    /// Whether the last snapshot is one a waiter needing tick `need` under `generation`
    /// accepts.
    fn serves(&self, need: u64, generation: u64) -> bool {
        matches!(&self.last, Some((t, g, _)) if *t >= need && *g == generation)
    }

    /// Whether the tick in flight is one a waiter needing tick `need` under `generation`
    /// will accept: such a waiter waits for it, as a launch once waited for its own list.
    fn coming(&self, need: u64, generation: u64) -> bool {
        matches!(self.in_flight, Some((t, g)) if t >= need && g == generation)
    }

    /// Whether a blocked waiter still has no snapshot it accepts.
    fn unmet(&self) -> bool {
        self.wants
            .values()
            .any(|&(need, g, _)| !self.serves(need, g))
    }

    /// Whether a blocked waiter waits for its first look and no tick began since it
    /// registered: the next tick need not wait out the pause.
    fn first_look(&self) -> bool {
        self.wants
            .values()
            .any(|&(need, _, first)| first && need >= self.next_tick)
    }
}

/// The one thread that reads the server's pane list for every launch waiting on a pane (a
/// seen wait or an early-exit watch), so the server is asked once per tick however many
/// launches wait. Each tick is numbered, and stamped with the server generation, both taken
/// before its list is read and with no lock held while it is read; a [`Waiter`] accepts only
/// a tick numbered at or after its registration, of its own generation. So a list that
/// began before a pane existed never says it is gone, nor does a list of an older server.
///
/// The thread (`keitora-pane-poller`) starts with the first [`PanePoller::watch`] while none
/// runs, ticks only while a waiter wants a snapshot (at most every [`SEEN_POLL`]), and exits
/// once no waiter is left.
pub(crate) struct PanePoller {
    host: Arc<dyn SessionHost>,
    generation: Arc<AtomicU64>,
    state: Mutex<PollState>,
    cv: Condvar,
    /// Waiters ever registered (tests count watches with it).
    #[cfg(test)]
    watched: AtomicU64,
}

/// One launch's wait on one pane through the [`PanePoller`]: registered right after its
/// pane exists, it reads only the ticks that began after that, of its own generation.
pub(crate) struct Waiter {
    poller: Arc<PanePoller>,
    id: u64,
    pane: String,
    /// The first tick number it accepts.
    need: u64,
    /// Whether it took no snapshot yet.
    first: bool,
    /// The server generation it was registered under.
    generation: u64,
}

impl PanePoller {
    /// A poller over `host`, stamping each tick with `generation`'s value.
    pub(crate) fn new(host: Arc<dyn SessionHost>, generation: Arc<AtomicU64>) -> Arc<PanePoller> {
        Arc::new(PanePoller {
            host,
            generation,
            state: Mutex::new(PollState::default()),
            cv: Condvar::new(),
            #[cfg(test)]
            watched: AtomicU64::new(0),
        })
    }

    /// Wait on `pane` from now on: only ticks numbered from the next one, under the current
    /// generation, count. Starts the thread if none runs.
    pub(crate) fn watch(self: &Arc<Self>, pane: &str) -> Waiter {
        #[cfg(test)]
        self.watched.fetch_add(1, Ordering::SeqCst);
        let mut st = lock(&self.state);
        st.waiters += 1;
        st.next_id += 1;
        let waiter = Waiter {
            poller: Arc::clone(self),
            id: st.next_id,
            pane: pane.to_string(),
            need: st.next_tick,
            first: true,
            generation: self.generation.load(Ordering::SeqCst),
        };
        self.ensure_running(&mut st);
        waiter
    }

    /// Start the thread unless it runs. A thread that can't be spawned leaves every wait to
    /// time out (unknown), and the next want tries again.
    fn ensure_running(self: &Arc<Self>, st: &mut PollState) {
        if st.running {
            return;
        }
        let me = Arc::clone(self);
        let spawned = std::thread::Builder::new()
            .name("keitora-pane-poller".into())
            .spawn(move || me.run());
        st.running = spawned.is_ok();
    }

    fn wait<'a>(
        &self,
        st: MutexGuard<'a, PollState>,
        timeout: Option<Duration>,
    ) -> MutexGuard<'a, PollState> {
        match timeout {
            Some(t) => {
                self.cv
                    .wait_timeout(st, t)
                    .unwrap_or_else(PoisonError::into_inner)
                    .0
            }
            None => self.cv.wait(st).unwrap_or_else(PoisonError::into_inner),
        }
    }

    /// The thread: tick while a blocked waiter has no snapshot it accepts; exit once none
    /// is registered.
    fn run(self: Arc<Self>) {
        // A list that panics (a test's hook) ends the thread; the next want restarts it.
        struct Unwound<'a>(&'a PanePoller);
        impl Drop for Unwound<'_> {
            fn drop(&mut self) {
                if std::thread::panicking() {
                    let mut st = lock(&self.0.state);
                    st.running = false;
                    st.in_flight = None;
                    drop(st);
                    self.0.cv.notify_all();
                }
            }
        }
        let _unwound = Unwound(&self);
        loop {
            let mut st = lock(&self.state);
            let (t, g) = loop {
                if st.waiters == 0 {
                    // Under the same hold as the check, so a watch now starts a new thread.
                    st.running = false;
                    return;
                }
                if !st.unmet() {
                    st = self.wait(st, None);
                    continue;
                }
                let now = Instant::now();
                match st.last_start.map(|s| s + SEEN_POLL) {
                    Some(due) if due > now && !st.first_look() => {
                        st = self.wait(st, Some(due - now));
                        continue;
                    }
                    _ => {}
                }
                // The tick's number and generation, both before its list is read.
                let t = st.next_tick;
                st.next_tick += 1;
                st.last_start = Some(now);
                let g = self.generation.load(Ordering::SeqCst);
                st.in_flight = Some((t, g));
                break (t, g);
            };
            drop(st);
            // No lock held: a list may run anything (a test's hook runs a quit check).
            let listed = self
                .host
                .list()
                .map(|panes| panes.into_iter().map(|p| p.pane_id).collect())
                .map_err(|_| ());
            let mut st = lock(&self.state);
            st.last = Some((t, g, listed));
            st.in_flight = None;
            drop(st);
            self.cv.notify_all();
        }
    }

    /// Whether the thread runs.
    #[cfg(test)]
    pub(crate) fn running(&self) -> bool {
        lock(&self.state).running
    }

    /// Waiters registered so far.
    #[cfg(test)]
    pub(crate) fn watched(&self) -> u64 {
        self.watched.load(Ordering::SeqCst)
    }
}

impl Waiter {
    /// The next fresh snapshot's word on this pane, waiting no later than `until` unless a
    /// tick it accepts is already being read (that one is waited for): the first tick at or
    /// after the one it needs, under its own generation (others are skipped). Each accepted
    /// snapshot moves the need past it.
    ///
    /// Once the server generation moved on from its own, no tick it accepts will come: it
    /// stops wanting one and answers [`Listed::Unknown`] within [`SEEN_POLL`] (never later
    /// than `until`), so its caller looks at `still()` again and stops, or goes on paced as
    /// if the list couldn't be read, instead of sleeping out its whole deadline.
    pub(crate) fn next(&mut self, until: Instant) -> Listed {
        let poller = Arc::clone(&self.poller);
        let mut st = lock(&poller.state);
        let mut wants = false;
        // When a moved generation's pause ends.
        let mut moved_by: Option<Instant> = None;
        let out = loop {
            if let Some((t, _, listed)) = st
                .last
                .as_ref()
                .filter(|_| st.serves(self.need, self.generation))
            {
                self.need = t + 1;
                self.first = false;
                break match listed {
                    Ok(ids) if ids.contains(&self.pane) => Listed::Present,
                    Ok(_) => Listed::Gone,
                    Err(()) => Listed::Unknown,
                };
            }
            let now = Instant::now();
            if poller.generation.load(Ordering::SeqCst) != self.generation {
                if wants {
                    wants = false;
                    st.wants.remove(&self.id);
                }
                let by = *moved_by.get_or_insert_with(|| (now + SEEN_POLL).min(until));
                if now >= by {
                    break Listed::Unknown;
                }
                st = poller.wait(st, Some(by - now));
                continue;
            }
            // A list it will accept already being read is waited out, however long it
            // takes (the server's own call has its deadline).
            let coming = st.coming(self.need, self.generation);
            if now >= until && !coming {
                break Listed::Timeout;
            }
            if !wants {
                wants = true;
                st.wants
                    .insert(self.id, (self.need, self.generation, self.first));
                poller.cv.notify_all();
            }
            poller.ensure_running(&mut st);
            st = poller.wait(st, (!coming).then(|| until - now));
        };
        if wants {
            st.wants.remove(&self.id);
        }
        out
    }
}

impl Drop for Waiter {
    fn drop(&mut self) {
        lock(&self.poller.state).waiters -= 1;
        self.poller.cv.notify_all();
    }
}

/// Look at `pane`'s process list until it runs `exe`, at most `cap`; what it last said.
/// With a `waiter` (registered on `pane` once it existed), each look first waits for a fresh
/// pane list (one begun since the last look), up to the cap: no look is taken without one,
/// so a pane no longer listed answers [`Seen::Gone`] before its process list is read. A
/// list that can't be read is unknown, and the process list is read as without one; with
/// no fresh list by the cap, the last look is the process list's alone. Without a waiter
/// the looks are [`SEEN_POLL`] apart. Before each look `still()` must hold, else
/// [`Seen::Stopped`]. Processes are judged by `flavor`'s rules.
pub(crate) fn wait_seen(
    flavor: Flavor,
    io: &dyn PaneIo,
    mut waiter: Option<&mut Waiter>,
    pane: &HostPane,
    exe: &Path,
    cap: Duration,
    still: &dyn Fn() -> bool,
) -> Seen {
    let until = Instant::now() + cap;
    loop {
        if !still() {
            return Seen::Stopped;
        }
        // The fresh list gates and paces the looks; without one, they sleep.
        let listed = waiter.as_deref_mut().map(|w| w.next(until));
        if listed == Some(Listed::Gone) {
            return Seen::Gone;
        }
        let last = seen(flavor, io, pane, exe);
        if last == Seen::Runs || Instant::now() >= until {
            return last;
        }
        if listed.is_none() {
            std::thread::sleep(SEEN_POLL);
        }
    }
}

/// Whether `pane` is seen running `exe` within `cap`, by `flavor`'s rules.
pub(crate) fn wait_runs(
    flavor: Flavor,
    io: &dyn PaneIo,
    pane: &HostPane,
    exe: &Path,
    cap: Duration,
) -> bool {
    wait_seen(flavor, io, None, pane, exe, cap, &|| true) == Seen::Runs
}

/// Whether `waiter`'s pane leaves the server's pane list within `window`, read on each
/// fresh tick (the first waited for up to [`SEEN_CAP`], however short the window). A list that can't be read is unknown: the watch goes on, and it is never
/// taken for an exit. Before each read `still()` must hold, else [`Watch::Stopped`].
pub(crate) fn watch_window(
    waiter: &mut Waiter,
    window: Duration,
    still: &dyn Fn() -> bool,
) -> Watch {
    let start = Instant::now();
    let until = start + window;
    // The first look waits for a fresh list even past a short window (up to the seen cap):
    // a watch never ends Stayed without one list read since it began.
    let mut by = until.max(start + SEEN_CAP);
    // Whether the window ran out between looks: one last fresh list, begun after its end,
    // decides (as a look that woke late still read the list).
    let mut last_look = false;
    loop {
        if !still() {
            return Watch::Stopped;
        }
        match waiter.next(by) {
            Listed::Gone => return Watch::Gone,
            Listed::Timeout if !last_look => {
                last_look = true;
                by = Instant::now() + SEEN_CAP;
                continue;
            }
            Listed::Timeout => return Watch::Stayed,
            Listed::Present | Listed::Unknown => {}
        }
        if last_look || Instant::now() >= until {
            return Watch::Stayed;
        }
        by = until;
    }
}

/// Type `text` into `pane` and press Enter `delay` later. An Enter that fails presses
/// Escape (best effort) to clear the line it never sent, so a retry doesn't type it twice.
pub(crate) fn type_and_submit(
    io: &dyn PaneIo,
    pane: &HostPane,
    text: &str,
    delay: Duration,
) -> Result<(), HostError> {
    io.send_text(pane, text)?;
    submit(io, pane, delay)
}

/// Press Enter `delay` after what was typed; an Enter that fails presses Escape to clear it.
fn submit(io: &dyn PaneIo, pane: &HostPane, delay: Duration) -> Result<(), HostError> {
    std::thread::sleep(delay);
    io.send_keys(pane, PaneKey::Enter).inspect_err(|_| {
        let _ = io.send_keys(pane, PaneKey::Escape);
    })
}

/// The start of a refusal saying the agent in a worktree (the rest) isn't idle.
const NOT_IDLE: &str = "the agent isn't idle in @";
/// The start of an error saying a prompt may have reached the agent in a worktree (the
/// rest): its call timed out or ended without an answer, so it is never sent again.
const MAY_HAVE_LANDED: &str = "the prompt may have reached the agent in @";

/// What a failed agent prompt (from [`PaneControl::paste_line`] on real projects) means to
/// its caller.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum PromptFailure {
    /// The server found the agent busy: nothing was sent.
    NotIdle,
    /// The call timed out or ended unanswered: it may have been sent.
    MayHaveLanded,
    /// Refused or failed before anything was sent.
    Other,
}

/// What `e` (a prompt's error) means.
pub(crate) fn prompt_failure(e: &PaneError) -> PromptFailure {
    let m = e.to_string();
    if m.starts_with(NOT_IDLE) {
        PromptFailure::NotIdle
    } else if m.starts_with(MAY_HAVE_LANDED) {
        PromptFailure::MayHaveLanded
    } else {
        PromptFailure::Other
    }
}

/// What a failed agent prompt into `wt` means: the server's refusals (nothing was sent),
/// busy ([`NOT_IDLE`]), and a call that timed out or ended with no answer
/// ([`MAY_HAVE_LANDED`]).
fn prompt_error(wt: &str, e: &HostError) -> PaneError {
    let m = e.to_string();
    if matches!(e, HostError::Refused(_) | HostError::Down(_)) {
        return PaneError::Refused(format!("could not prompt the agent in @{wt}: {m}"));
    }
    if m.contains("agent_not_idle") {
        return PaneError::Refused(format!("{NOT_IDLE}{wt}"));
    }
    if m.contains("bracketed_paste_off") {
        return PaneError::Refused(format!(
            "the agent in @{wt} hasn't turned bracketed paste on, so a prompt of more than one \
             line would be submitted line by line"
        ));
    }
    if m.contains("herdr error ") {
        return PaneError::Refused(format!("the server refused the prompt for @{wt}: {m}"));
    }
    if m.contains("timed out") || m.contains("exited with") {
        return PaneError::Failed(format!("{MAY_HAVE_LANDED}{wt} ({m})"));
    }
    PaneError::Failed(format!("could not prompt the agent in @{wt}: {m}"))
}

/// Why a line wasn't typed into `wt`'s session.
fn not_running(wt: &str) -> PaneError {
    PaneError::Refused(format!("the agent in @{wt} isn't running"))
}

/// Why a line isn't typed into `wt`'s session whose agent was never confirmed running.
fn unconfirmed(wt: &str) -> PaneError {
    PaneError::Refused(format!("the agent in @{wt} can't be confirmed running"))
}

/// The handoff's text rules: no control character and no leading `-` (`Refused` with the
/// text's own reason), at most [`SEND_MAX`] bytes.
fn check_text(text: &str) -> Result<(), PaneError> {
    if text.len() > SEND_MAX {
        return Err(PaneError::Refused(
            "the handoff summary is over 8 KiB".into(),
        ));
    }
    if text.is_empty() || text.starts_with('-') || text.chars().any(char::is_control) {
        return Err(PaneError::Refused("the handoff text can't be typed".into()));
    }
    Ok(())
}

/// The home's worktree sessions as the flows' panes. Keys carry the resolved project
/// name; the sessions are keyed by registry key, so each call maps the name through the
/// registry first.
pub(crate) struct SessionPanes {
    pub(crate) sessions: Arc<Sessions>,
    pub(crate) state: Weak<State>,
}

impl SessionPanes {
    /// The backend and `key`'s registry key; `None` once the backend is gone or when the
    /// name doesn't resolve to exactly one registered project.
    fn resolve(&self, key: &SessionKey) -> Option<(Arc<State>, String)> {
        let state = self.state.upgrade()?;
        let (reg, _) = state.project_by_name(&key.project)?;
        Some((state, reg))
    }

    /// The live binding of `key`, with the backend and the registry key.
    fn binding(&self, key: &SessionKey) -> Option<(Arc<State>, String, Binding)> {
        let (state, reg) = self.resolve(key)?;
        let b = self.sessions.map().get(&reg, &key.worktree)?;
        Some((state, reg, b))
    }

    /// Whether `b`'s pane may take a line now: the worktree's registry CLI runs in it, other
    /// than its shell ([`runs_agent_cli`]). No ancestor walk: the server scopes the list to
    /// the pane.
    fn runs_agent(&self, state: &State, reg: &str, wt: &str, b: &Binding) -> bool {
        let Some(cli) = state.cli_of(reg, wt) else {
            return false;
        };
        let io = self.sessions.io();
        io.processes(&b.pane()).is_ok_and(|procs| {
            runs_agent_cli(self.sessions.flavor(), &*io, &procs, cli, b.via_shim)
        })
    }

    /// `key`'s live binding when its pane may take a line now, or why not: none runs, its
    /// agent was never confirmed, or the pane doesn't take lines.
    fn ready_binding(&self, key: &SessionKey) -> Result<Binding, PaneError> {
        let wt = &key.worktree;
        let (state, reg, b) = self.binding(key).ok_or_else(|| not_running(wt))?;
        if b.unsendable {
            return Err(unconfirmed(wt));
        }
        if !self.runs_agent(&state, &reg, wt, &b) {
            return Err(not_running(wt));
        }
        Ok(b)
    }

    /// Prompt the agent in `key`'s lane: into a ready binding, through the server's agent
    /// prompt (which checks again that the agent is idle and the pane's foreground program,
    /// all before anything is sent). An agent that is busy after all is [`NOT_IDLE`].
    fn prompt_live_agent(&self, key: &SessionKey, text: &str) -> Result<(), PaneError> {
        let wt = &key.worktree;
        let b = self.ready_binding(key)?;
        self.sessions
            .io()
            .agent_prompt(&b.pane(), text)
            .map_err(|e| prompt_error(wt, &e))
    }
}

impl SessionPanes {
    /// Type a live transfer's handoff summary into `key`'s lane: only into the worktree's own
    /// agent CLI running there (the Claude the transfer relaunched), as every line
    /// ([`SessionPanes::runs_agent`]).
    fn write_handoff(&self, key: &SessionKey, text: &str, delay_ms: u32) -> Result<(), PaneError> {
        let wt = &key.worktree;
        let (state, reg, b) = self.binding(key).ok_or_else(|| not_running(wt))?;
        if b.unsendable {
            return Err(unconfirmed(wt));
        }
        if !self.runs_agent(&state, &reg, wt, &b) {
            return Err(not_running(wt));
        }
        check_text(text)?;
        let delay = Duration::from_millis(u64::from(delay_ms));
        type_and_submit(&*self.sessions.io(), &b.pane(), text, delay)
            .map_err(|e| PaneError::Failed(e.to_string()))
    }
}

/// The panes a live transfer's handoff summary is typed through: [`SessionPanes`] in all
/// but `write_line`, which types only as [`SessionPanes::write_handoff`] allows. The
/// backend builds one only for a handoff its own Codex -> Claude move left pending, and
/// only for that call.
pub(crate) struct HandoffPanes(SessionPanes);

impl HandoffPanes {
    pub(crate) fn new(sessions: Arc<Sessions>, state: Weak<State>) -> HandoffPanes {
        HandoffPanes(SessionPanes { sessions, state })
    }
}

impl PaneControl for HandoffPanes {
    fn is_terminated(&self, key: &SessionKey) -> bool {
        self.0.is_terminated(key)
    }

    fn live_gen(&self, key: &SessionKey) -> Result<Option<u64>, PaneError> {
        self.0.live_gen(key)
    }

    /// Never: typing the summary closes nothing.
    fn kill(&self, _: &SessionKey, _: u64) -> Result<(), PaneError> {
        Err(PaneError::Refused(
            "typing the handoff summary closes no session".into(),
        ))
    }

    fn is_live(&self, key: &SessionKey) -> bool {
        self.0.is_live(key)
    }

    fn write_line(&self, key: &SessionKey, text: &str, delay_ms: u32) -> Result<(), PaneError> {
        self.0.write_handoff(key, text, delay_ms)
    }

    /// Never: typing the summary keeps the resume rows as they are.
    fn set_resume_record(&self, _: &SessionKey, _: ResumeRecord) -> Result<(), PaneError> {
        Err(PaneError::Refused(
            "typing the handoff summary keeps the resume rows".into(),
        ))
    }
}

impl PaneControl for SessionPanes {
    /// The ready binding's pane in one `agent list` read.
    fn lane_agent(
        &self,
        key: &SessionKey,
    ) -> Result<Option<keitora_core::herdr_agents::AgentInfo>, PaneError> {
        let b = self.ready_binding(key)?;
        let pane = b.pane();
        let agents = self.sessions.host().agents().map_err(|e| {
            PaneError::Refused(format!("could not read @{}'s agent: {e}", key.worktree))
        })?;
        Ok(agents.into_iter().find(|a| a.pane_id == pane.pane_id))
    }

    fn is_terminated(&self, key: &SessionKey) -> bool {
        self.resolve(key)
            .is_some_and(|(_, reg)| self.sessions.is_terminated(&reg, &key.worktree))
    }

    fn live_gen(&self, key: &SessionKey) -> Result<Option<u64>, PaneError> {
        let (_, reg) = self
            .resolve(key)
            .ok_or_else(|| PaneError::Failed(format!("project {}", key.project)))?;
        Ok(self.sessions.map().get(&reg, &key.worktree).map(|b| b.gen))
    }

    /// Close the session's pane and clear its live flag; it is never marked terminated.
    fn kill(&self, key: &SessionKey, gen: u64) -> Result<(), PaneError> {
        let Some((state, reg, b)) = self.binding(key) else {
            return Ok(());
        };
        if b.gen != gen {
            return Ok(());
        }
        self.sessions
            .release(&state, &reg, &key.worktree)
            .map_err(|e| PaneError::Failed(e.message().to_string()))
    }

    fn is_live(&self, key: &SessionKey) -> bool {
        self.binding(key).is_some()
    }

    /// Type `text` and press Enter `delay_ms` later, only into a live binding whose pane
    /// runs the worktree's agent CLI. An Enter that fails presses Escape to clear the line.
    fn write_line(&self, key: &SessionKey, text: &str, delay_ms: u32) -> Result<(), PaneError> {
        let b = self.ready_binding(key)?;
        check_text(text)?;
        let delay = Duration::from_millis(u64::from(delay_ms));
        type_and_submit(&*self.sessions.io(), &b.pane(), text, delay)
            .map_err(|e| PaneError::Failed(e.to_string()))
    }

    /// A transfer's resume row: its Codex thread replaces whatever the row held, and a
    /// cleared record forgets the conversation (never resumed again).
    fn set_resume_record(&self, key: &SessionKey, record: ResumeRecord) -> Result<(), PaneError> {
        let store = self.sessions.resume_store();
        match record {
            ResumeRecord::Codex { thread_id } => store
                .replace(key, CliKind::Codex, &thread_id)
                .map_err(PaneError::Failed),
            ResumeRecord::Cleared => {
                store.clear(key);
                Ok(())
            }
        }
    }

    /// Prompt the agent with `text` through the server's own agent prompt (one call,
    /// checked server-side: idle, the pane's foreground program, bracketed as the agent asked
    /// for, then Enter), only into a ready binding. `delay_ms` is the server's.
    fn paste_line(&self, key: &SessionKey, text: &str, _delay_ms: u32) -> Result<(), PaneError> {
        self.prompt_live_agent(key, text)
    }
}

/// A drive `read` served from the session's pane.
pub(crate) struct SessionReader {
    pub(crate) sessions: Arc<Sessions>,
}

impl PaneReader for SessionReader {
    fn read(&self, key: &str, worktree: &str, lines: u32) -> Result<String, String> {
        let b = self
            .sessions
            .map()
            .get(key, worktree)
            .ok_or("no pane is running")?;
        self.sessions
            .io()
            .read(&b.pane(), lines.clamp(1, READ_MAX))
            .map_err(|e| e.to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sessions::fake::FakeHost;

    #[test]
    fn only_the_cli_s_own_program_counts_as_its_agent() {
        for (image, yes) in [
            (r"C:\Users\x\.local\bin\claude.exe", true),
            (r"C:\Users\x\.local\bin\CLAUDE.EXE", true),
            ("/Users/me/.local/bin/claude", true),
            (r"C:\Program Files\nodejs\node.exe", false),
            (r"C:\Windows\System32\cmd.exe", false),
            (r"C:\Users\x\bin\claude-helper.exe", false),
            (r"C:\Users\x\bin\claude.exe.bak", false),
            ("", false),
        ] {
            assert_eq!(image_is_binary(image, "claude"), yes, "{image}");
        }
        assert!(!image_is_binary("claude", ""));
    }

    #[test]
    fn the_shell_itself_and_an_empty_list_are_no_agent() {
        let shell_only = procs(Some(7), &[7]);
        // On Windows the shell's own pid is never the agent, whatever it runs.
        let io = host_of(&[(7, r"C:\Users\x\.local\bin\codex.exe")]);
        assert!(!runs_agent_cli(
            Flavor::Windows,
            &io,
            &shell_only,
            CliKind::Codex,
            false
        ));
        // On Unix a shell's pid that runs the agent's program is the agent
        // (`an_agent_that_took_its_panes_shells_place_is_seen`); one still running the shell
        // is not, nor is a shim with nothing besides it.
        let shell = host_of(&[(7, "/bin/zsh")]);
        for via_shim in [false, true] {
            assert!(!runs_agent_cli(
                Flavor::Unix,
                &shell,
                &shell_only,
                CliKind::Codex,
                via_shim
            ));
        }
        for flavor in [Flavor::Windows, Flavor::Unix] {
            let empty = procs(Some(1), &[]);
            assert!(!runs_agent_cli(flavor, &io, &empty, CliKind::Codex, false));
            let agent = procs(Some(1), &[7]);
            assert!(runs_agent_cli(flavor, &io, &agent, CliKind::Codex, false));
            assert!(
                !runs_agent_cli(flavor, &io, &agent, CliKind::Claude, false),
                "another CLI's"
            );
        }
    }

    fn host_of(images: &[(u32, &str)]) -> FakeHost {
        let io = FakeHost::default();
        for (pid, image) in images {
            io.images.lock().unwrap().insert(*pid, (*image).into());
        }
        io
    }

    fn procs(shell_pid: Option<u32>, pids: &[u32]) -> PaneProcesses {
        PaneProcesses {
            shell_pid,
            pids: pids.to_vec(),
        }
    }

    #[test]
    fn on_unix_the_shells_pid_is_the_agent_once_it_took_the_shells_place() {
        let all = |images: &[(u32, &str)], p: &PaneProcesses| {
            candidate_pids(Flavor::Unix, &host_of(images), p)
        };
        let claude = (7, "/Users/me/bin/claude");
        assert_eq!(all(&[claude], &procs(Some(7), &[7])), [7]);
        assert_eq!(all(&[claude], &procs(Some(7), &[])), [7], "unlisted");
        for shell in [
            "/bin/zsh",
            "/bin/bash",
            "/opt/homebrew/bin/fish",
            "/bin/sh",
            "/bin/tcsh",
            "/opt/homebrew/bin/nu",
            "-zsh",
            "",
        ] {
            let none = all(&[(7, shell)], &procs(Some(7), &[7]));
            assert!(none.is_empty(), "{shell:?}: {none:?}");
        }
        assert!(all(&[], &procs(Some(7), &[7])).is_empty(), "unknown image");
        // A shell's own child shell (its startup files') is no agent; a program is.
        let zsh = (7, "/bin/zsh");
        let node = (9, "/opt/homebrew/bin/node");
        assert!(all(&[zsh, (8, "/bin/zsh")], &procs(Some(7), &[8, 7])).is_empty());
        assert_eq!(all(&[zsh, node], &procs(Some(7), &[7, 9])), [9]);
        assert_eq!(all(&[zsh], &procs(Some(7), &[9])), [9], "as before");
        assert_eq!(all(&[zsh, (9, "")], &procs(Some(7), &[9])), [9]);
        assert_eq!(all(&[claude, node], &procs(Some(7), &[9, 7])), [9, 7]);
    }

    #[test]
    fn on_windows_the_shells_pid_is_never_the_agent() {
        let io = host_of(&[(7, r"C:\x\claude.exe"), (8, r"C:\x\cmd.exe")]);
        let of = |p: &PaneProcesses| candidate_pids(Flavor::Windows, &io, p);
        assert!(of(&procs(Some(7), &[7])).is_empty());
        assert_eq!(of(&procs(Some(7), &[7, 8, 9])), [8, 9]);
        assert_eq!(of(&procs(None, &[7])), [7]);
    }

    /// The agent took the shell's place: seen, and it counts as running.
    #[cfg(target_os = "macos")]
    #[test]
    fn an_agent_that_took_its_panes_shells_place_is_seen() {
        use crate::sessions::fake::Procs;
        let io = host_of(&[(7, "/Users/me/bin/claude")]);
        let p = procs(Some(7), &[7]);
        assert!(runs_agent_cli(
            io.rules().flavor(),
            &io,
            &p,
            CliKind::Claude,
            false
        ));
        assert!(!runs_agent_cli(
            io.rules().flavor(),
            &io,
            &p,
            CliKind::Codex,
            false
        ));
        io.start().unwrap();
        let pane = io.create(Path::new("/t/wt"), &[], None).unwrap();
        *io.procs.lock().unwrap() = Procs::Fixed(Ok(p));
        let exe = Path::new("/Users/me/bin/claude");
        assert_eq!(seen(io.rules().flavor(), &io, &pane, exe), Seen::Runs);
        io.images.lock().unwrap().insert(7, "/bin/zsh".into());
        assert_eq!(
            seen(io.rules().flavor(), &io, &pane, exe),
            Seen::Others,
            "still the shell"
        );
        // A script runs as its interpreter: only a launch through one counts it.
        let io = host_of(&[(7, "/opt/homebrew/bin/node")]);
        let p = procs(Some(7), &[7]);
        assert!(runs_agent_cli(
            io.rules().flavor(),
            &io,
            &p,
            CliKind::Codex,
            true
        ));
        assert!(!runs_agent_cli(
            io.rules().flavor(),
            &io,
            &p,
            CliKind::Codex,
            false
        ));
        let io = host_of(&[(7, "/bin/zsh")]);
        assert!(!runs_agent_cli(
            io.rules().flavor(),
            &io,
            &procs(Some(7), &[7]),
            CliKind::Codex,
            true
        ));
    }

    #[cfg(unix)]
    #[test]
    fn a_script_or_a_link_to_another_name_is_a_shim() {
        use std::os::unix::fs::symlink;
        let tmp = tempfile::tempdir().unwrap();
        let at = |p: &str| tmp.path().join(p);
        for dir in ["bin", "versions", "other"] {
            std::fs::create_dir(at(dir)).unwrap();
        }
        std::fs::write(at("bin/codex"), "#!/usr/bin/env node\n").unwrap();
        assert!(is_shim(&at("bin/codex")));
        std::fs::write(at("bin/agy"), b"\xcf\xfa\xed\xfe").unwrap();
        assert!(!is_shim(&at("bin/agy")));
        std::fs::write(at("bin/empty"), "").unwrap();
        assert!(!is_shim(&at("bin/empty")));
        std::fs::write(at("versions/2.1.139"), b"\xcf\xfa\xed\xfe").unwrap();
        symlink(at("versions/2.1.139"), at("bin/claude")).unwrap();
        assert!(is_shim(&at("bin/claude")));
        symlink(at("bin/agy"), at("other/agy")).unwrap();
        assert!(!is_shim(&at("other/agy")));
        assert!(!is_shim(&at("bin/gone")));
    }

    /// A `.cmd` or a `.bat` is a shim, whatever its case; nothing else is.
    #[test]
    fn a_batch_file_is_a_shim() {
        for (exe, yes) in [
            (r"C:\npm\claude.cmd", true),
            (r"C:\npm\codex.BAT", true),
            (r"C:\npm\codex.Cmd", true),
            (r"C:\bin\claude.exe", false),
            (r"C:\npm\claude.ps1", false),
            (r"C:\npm\claude", false),
        ] {
            assert_eq!(is_shim(Path::new(exe)), yes, "{exe}");
        }
    }

    /// A pane launched through a shim runs its agent while any process besides its shell
    /// runs (`node.exe` running the CLI's script), never with its shell alone, an empty
    /// list or no shell to tell it from; without the shim the interpreter is no agent.
    #[test]
    fn a_shim_launched_pane_runs_its_agent_through_any_process_besides_the_shell() {
        let io = FakeHost::default();
        io.images
            .lock()
            .unwrap()
            .insert(7, r"C:\Program Files\nodejs\node.exe".into());
        let node = PaneProcesses {
            shell_pid: Some(1),
            pids: vec![1, 7],
        };
        assert!(runs_agent_cli(
            io.rules().flavor(),
            &io,
            &node,
            CliKind::Claude,
            true
        ));
        assert!(!runs_agent_cli(
            io.rules().flavor(),
            &io,
            &node,
            CliKind::Claude,
            false
        ));
        for (shell_pid, pids) in [(Some(1), vec![1]), (Some(1), vec![]), (None, vec![7])] {
            let procs = PaneProcesses { shell_pid, pids };
            assert!(
                !runs_agent_cli(io.rules().flavor(), &io, &procs, CliKind::Claude, true),
                "{procs:?}"
            );
        }
    }
}
