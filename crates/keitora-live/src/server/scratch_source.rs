//! Scratch panes on a herdr server, one per lane, behind the seam.
//!
//! Safety, on top of what [`crate::server::scratch`] and [`crate::server::owned`] already
//! enforce (exact argv shapes, own panes only, the ledger and the sweep):
//! - **One serial queue.** A single worker thread runs every herdr job that
//!   changes the server, in order: the startup sweep first, then each create
//!   and each close. Two creates never overlap, a create never races the
//!   sweep, and a close never runs while a create is in flight.
//! - **A cap that counts creates in flight.** At most `cap` lanes hold a pane
//!   or are getting one. Opening one more evicts the least recently used
//!   *live* pane; a lane whose create is still running is never chosen, and
//!   when every slot is such a lane the open is refused
//!   ([`SourceError::AtCapacity`]). A create whose lane was closed while it
//!   ran holds no slot: the serial queue closes its pane as soon as it
//!   returns, before the next create starts, so the server still never holds
//!   more than `cap`. Opening that lane again queues a new create behind it.
//!   The shell keeps at most `cap` panes and closes its own before opening
//!   another, so it decides which of its panes go; this eviction is a backstop.
//! - **Evicting** tells the pane ([`PaneEvent::Evicted`], and its event
//!   stream ends) and hands its guard to the worker, which closes the pane.
//!   Closing a lane whose create is in flight only marks it; the pane is
//!   closed once the create returns.
//! - **Everything is closed on drop**, through the same queue.
//!
//! - **Streams name own panes only.** The handle's [`StreamTarget`] is the
//!   pane's terminal id behind an [`OwnedPort`], which refuses to open a
//!   stream to a terminal this run did not create (or has closed).
//!
//! Opening a lane runs `workspace create` on the worker and hands back the
//! pane's stream target: the pane connects its byte stream there (the hello
//! takes control at the measured size, and the Snapshot is its first paint).
//! The port is the private server's client socket, which the isolated guards
//! checked ([`fixed_ports`]). The pane then runs the cmd ready gate on its own model
//! ([`Readiness::Gate`], [`keitora_terminal::ready_gate`]). Nothing is forwarded from
//! here: output, input and resizes travel on the stream.

use std::path::PathBuf;
use std::sync::mpsc;
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;

use keitora_term::stream::{Link, LinkError, PaneId, Size, StreamPort};

use crate::server::herdr::{HerdrClient, Runner, ServerStatus};
use crate::server::owned::OwnedPanes;
use crate::server::scratch::{new_run_id, OsProcesses, Scratch, ScratchGuard, SweepReport};
pub use keitora_terminal::ready_gate::GateTiming;
use keitora_terminal::source::lru::{end_stream, LruLanes};
use keitora_terminal::source::{
    ready, PaneEvent, PaneHandle, PaneSize, Pending, Readiness, SourceError, StreamTarget,
    TerminalSource,
};

/// The most Scratch panes open (or opening) at once.
pub const SCRATCH_CAP: usize = 4;

/// How a [`ScratchSource`] behaves.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ScratchConfig {
    pub cap: usize,
    pub gate: GateTiming,
}

impl Default for ScratchConfig {
    fn default() -> Self {
        Self {
            cap: SCRATCH_CAP,
            gate: GateTiming::default(),
        }
    }
}

/// Where a server's panes get their byte streams: a port for the server
/// `status` describes. Tests hand back an in-memory one.
pub type StreamPorts = Box<dyn Fn(&ServerStatus) -> Result<Arc<dyn StreamPort>, String> + Send>;

/// One port whatever the status says: a private server whose client socket
/// the isolated guards already checked.
pub fn fixed_ports(port: Arc<dyn StreamPort>) -> StreamPorts {
    Box::new(move |_| Ok(port.clone()))
}

/// A port that opens a stream only to a terminal this run created and still
/// owns: anything else is refused before the inner port is asked.
pub struct OwnedPort {
    inner: Arc<dyn StreamPort>,
    owned: OwnedPanes,
}

impl OwnedPort {
    pub fn new(inner: Arc<dyn StreamPort>, owned: OwnedPanes) -> Self {
        Self { inner, owned }
    }
}

impl StreamPort for OwnedPort {
    fn open(
        &self,
        pane: &PaneId,
        size: Size,
        history_rows: u16,
    ) -> Result<Box<dyn Link>, LinkError> {
        if !self.owned.owns_terminal(&pane.0) {
            return Err(LinkError::NotFound);
        }
        let link = self.inner.open(pane, size, history_rows)?;
        keitora_probe_counters::stamps::stamp("pipe_open");
        Ok(link)
    }
}

/// A live pane's guard; `None` once evicted.
type Slot = Arc<Mutex<Option<ScratchGuard>>>;

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

enum Kind {
    Creating {
        ticket: u64,
        cancelled: bool,
    },
    Live {
        slot: Slot,
        tx: async_channel::Sender<PaneEvent>,
    },
}

impl Kind {
    /// A create whose lane was closed while it ran: it holds no slot.
    fn cancelled(&self) -> bool {
        matches!(
            self,
            Kind::Creating {
                cancelled: true,
                ..
            }
        )
    }
}

#[derive(Default)]
struct State {
    entries: LruLanes<Kind>,
    next_ticket: u64,
    shutting_down: bool,
    sweep: Option<Result<SweepReport, String>>,
}

impl State {
    /// Remove `lane` if it is still the create `ticket` made.
    fn forget_create(&mut self, lane: &str, ticket: u64) {
        if matches!(
            self.entries.get(lane),
            Some(Kind::Creating { ticket: t, .. }) if *t == ticket
        ) {
            self.entries.remove(lane);
        }
    }
}

/// Take a live entry apart: tell its stream, end it, and take its guard out
/// for the worker to drop. A create in flight yields nothing.
fn evict(kind: Kind) -> Option<Job> {
    match kind {
        Kind::Live { slot, tx } => {
            end_stream(&tx, Some(PaneEvent::Evicted));
            Some(Job::Drop(lock(&slot).take().map(Box::new)))
        }
        Kind::Creating { .. } => None,
    }
}

struct CreateJob {
    lane: String,
    ticket: u64,
    reply: async_channel::Sender<Result<PaneHandle, SourceError>>,
}

enum Job {
    Sweep,
    Create(CreateJob),
    /// Close a pane (dropping its guard does it).
    Drop(Option<Box<ScratchGuard>>),
    /// Reply once every job before it has run.
    Barrier(async_channel::Sender<()>),
    Shutdown,
}

/// Scratch panes on the live server, one per lane (see the module docs).
pub struct ScratchSource {
    state: Arc<Mutex<State>>,
    jobs: mpsc::Sender<Job>,
    worker: Option<JoinHandle<()>>,
    cap: usize,
}

impl ScratchSource {
    /// A source over `scratch` (its client, ledger and root), whose panes get
    /// their streams from `ports`. The startup sweep is queued first.
    pub fn new(
        scratch: Scratch,
        ports: StreamPorts,
        config: ScratchConfig,
    ) -> Result<Self, SourceError> {
        let state = Arc::new(Mutex::new(State::default()));
        let (jobs, rx) = mpsc::channel();
        let worker = Worker {
            scratch,
            ports,
            port: Err("the server status was not read".into()),
            state: state.clone(),
            gate: config.gate,
            jobs: jobs.clone(),
        };
        let handle = std::thread::Builder::new()
            .name("scratch-queue".into())
            .spawn(move || worker.run(rx))
            .map_err(|e| SourceError::Io(e.to_string()))?;
        let source = Self {
            state,
            jobs,
            worker: Some(handle),
            cap: config.cap.max(1),
        };
        source.send(Job::Sweep)?;
        Ok(source)
    }

    /// A source on the private server `runner` reaches, with streams from
    /// `ports`, its ledger and pane cwds under `root`, a fresh run id and the
    /// real process table: own panes only, the serial queue, the cap and the
    /// sweep.
    pub fn on(
        runner: Arc<dyn Runner>,
        root: PathBuf,
        config: ScratchConfig,
        ports: StreamPorts,
    ) -> Result<Self, SourceError> {
        let client = HerdrClient::new(runner, OwnedPanes::new());
        let scratch = Scratch::new(client, root, new_run_id(), Arc::new(OsProcesses));
        Self::new(scratch, ports, config)
    }

    fn send(&self, job: Job) -> Result<(), SourceError> {
        self.jobs.send(job).map_err(|_| SourceError::ShutDown)
    }

    /// Resolves once every job queued before it has run (the startup sweep
    /// included).
    pub fn idle(&self) -> Pending<()> {
        let (tx, rx) = async_channel::bounded(1);
        if self.send(Job::Barrier(tx)).is_err() {
            return ready(());
        }
        Box::pin(async move {
            let _ = rx.recv().await;
        })
    }

    /// The startup sweep's result, once it has run.
    pub fn sweep_report(&self) -> Option<Result<SweepReport, String>> {
        lock(&self.state).sweep.clone()
    }
}

impl TerminalSource for ScratchSource {
    /// The pane's size goes in its stream's hello, not into the create.
    fn open(&self, lane: &str, _size: PaneSize) -> Pending<Result<PaneHandle, SourceError>> {
        let (reply, rx) = async_channel::bounded(1);
        let admitted = {
            let mut st = lock(&self.state);
            if st.shutting_down {
                return ready(Err(SourceError::ShutDown));
            }
            // A lane whose create was cancelled may open again: the new create
            // queues behind the old one, which closes its pane when it returns.
            if st.entries.get(lane).is_some_and(|k| !k.cancelled()) {
                return ready(Err(SourceError::AlreadyOpen(lane.to_string())));
            }
            let mut evicted = None;
            let held = st.entries.count(|k, e| k != lane && !e.cancelled());
            if held >= self.cap {
                let Some(lru) = st.entries.lru(|e| matches!(e, Kind::Live { .. })) else {
                    return ready(Err(SourceError::AtCapacity));
                };
                evicted = st.entries.remove(&lru).and_then(evict);
            }
            st.next_ticket += 1;
            let ticket = st.next_ticket;
            st.entries.insert(
                lane,
                Kind::Creating {
                    ticket,
                    cancelled: false,
                },
            );
            (evicted, ticket)
        };
        let (evicted, ticket) = admitted;
        // The close goes first, so the server never holds more than the cap.
        let queued = evicted.map_or(Ok(()), |job| self.send(job)).and_then(|()| {
            self.send(Job::Create(CreateJob {
                lane: lane.to_string(),
                ticket,
                reply,
            }))
        });
        if let Err(e) = queued {
            lock(&self.state).forget_create(lane, ticket);
            return ready(Err(e));
        }
        Box::pin(async move { rx.recv().await.unwrap_or(Err(SourceError::ShutDown)) })
    }

    fn touch(&self, lane: &str) {
        lock(&self.state).entries.touch(lane);
    }

    fn close(&self, lane: &str) {
        let job = {
            let mut st = lock(&self.state);
            match st.entries.get_mut(lane) {
                Some(Kind::Creating { cancelled, .. }) => {
                    // Listed until its create returns, but it holds no slot.
                    *cancelled = true;
                    None
                }
                Some(_) => st.entries.remove(lane).and_then(evict),
                None => None,
            }
        };
        if let Some(job) = job {
            let _ = self.send(job);
        }
    }

    fn lanes(&self) -> Vec<String> {
        lock(&self.state).entries.ordered(|_| true)
    }
}

impl Drop for ScratchSource {
    fn drop(&mut self) {
        let jobs: Vec<Job> = {
            let mut st = lock(&self.state);
            st.shutting_down = true;
            let mut jobs = Vec::new();
            for lane in st.entries.keys() {
                match st.entries.get_mut(&lane) {
                    Some(Kind::Creating { cancelled, .. }) => *cancelled = true,
                    Some(_) => jobs.extend(st.entries.remove(&lane).and_then(evict)),
                    None => {}
                }
            }
            jobs
        };
        for job in jobs {
            let _ = self.jobs.send(job);
        }
        let _ = self.jobs.send(Job::Shutdown);
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}

/// The serial queue: every job that changes the server runs here, in order.
struct Worker {
    scratch: Scratch,
    ports: StreamPorts,
    /// The server's stream port, once its status was read (by the sweep).
    port: Result<Arc<dyn StreamPort>, String>,
    state: Arc<Mutex<State>>,
    gate: GateTiming,
    /// For handing a pane nobody is waiting for back to the queue.
    jobs: mpsc::Sender<Job>,
}

impl Worker {
    fn run(mut self, rx: mpsc::Receiver<Job>) {
        for job in rx {
            match job {
                Job::Sweep => {
                    let status = self.scratch.client().server_up();
                    self.port = match &status {
                        Ok(s) => (self.ports)(s),
                        Err(e) => Err(e.to_string()),
                    };
                    let report = status
                        .map_err(|e| e.to_string())
                        .and_then(|_| self.scratch.sweep().map_err(|e| e.to_string()));
                    if let Err(e) = &report {
                        eprintln!("keitora-terminal: startup sweep failed: {e}");
                    }
                    lock(&self.state).sweep = Some(report);
                }
                Job::Create(job) => self.create(job),
                Job::Drop(guard) => drop(guard),
                Job::Barrier(tx) => {
                    let _ = tx.send_blocking(());
                }
                Job::Shutdown => break,
            }
        }
    }

    fn create(&self, job: CreateJob) {
        let CreateJob {
            lane,
            ticket,
            reply,
        } = job;
        // A create still queued when its lane was closed (or the source began
        // shutting down) never runs.
        let skip = {
            let mut st = lock(&self.state);
            let why = drop_reason(&st, &lane, ticket);
            if why.is_some() {
                st.forget_create(&lane, ticket);
            }
            why
        };
        if let Some(why) = skip {
            let _ = reply.send_blocking(Err(why));
            return;
        }
        let made = self.port().and_then(|port| {
            let guard = self
                .scratch
                .create()
                .map_err(|e| SourceError::Create(e.to_string()))?;
            Ok((guard, port))
        });
        let (guard, port) = match made {
            Ok(made) => made,
            Err(e) => {
                lock(&self.state).forget_create(&lane, ticket);
                let _ = reply.send_blocking(Err(e));
                return;
            }
        };
        let pane = guard.pane().clone();
        let slot: Slot = Arc::new(Mutex::new(Some(guard)));
        let (tx, rx) = async_channel::unbounded();
        let refused = {
            let mut st = lock(&self.state);
            let why = drop_reason(&st, &lane, ticket);
            match why {
                None => {
                    if let Some(e) = st.entries.get_mut(&lane) {
                        *e = Kind::Live {
                            slot: slot.clone(),
                            tx: tx.clone(),
                        };
                    }
                }
                Some(_) => st.forget_create(&lane, ticket),
            }
            why
        };
        if let Some(why) = refused {
            // Closed (or shutting down) while it was being created: the create
            // has returned, so now the pane is closed.
            drop(lock(&slot).take());
            let _ = reply.send_blocking(Err(why));
            return;
        }
        let stream = StreamTarget {
            port: Arc::new(OwnedPort::new(port, self.scratch.client().owned().clone())),
            pane: PaneId(pane.terminal_id.clone()),
        };
        let readiness = Readiness::Gate {
            n: pane.n,
            timing: self.gate,
        };
        let handle = PaneHandle::new(lane.clone(), rx, stream, readiness).with_cwd(&pane.cwd);
        let delivered = reply.send_blocking(Ok(handle)).is_ok();
        if !delivered {
            // Nobody can use it: close it through the queue.
            let entry = lock(&self.state).entries.remove(&lane);
            if let Some(job) = entry.and_then(evict) {
                let _ = self.jobs.send(job);
            }
        }
    }

    /// The server's stream port; without one no pane is created (nothing could
    /// show it).
    fn port(&self) -> Result<Arc<dyn StreamPort>, SourceError> {
        self.port
            .clone()
            .map_err(|e| SourceError::Attach(format!("no stream port: {e}")))
    }
}

/// Why `lane`'s create `ticket` must not run, or, once it has run, must not
/// become a live pane.
fn drop_reason(st: &State, lane: &str, ticket: u64) -> Option<SourceError> {
    if st.shutting_down {
        return Some(SourceError::ShutDown);
    }
    match st.entries.get(lane) {
        Some(Kind::Creating {
            ticket: t,
            cancelled,
        }) if *t == ticket => cancelled.then_some(SourceError::Cancelled),
        _ => Some(SourceError::Cancelled),
    }
}

#[cfg(test)]
mod tests;
