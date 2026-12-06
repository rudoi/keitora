//! The recovery driver: the one thread that owns the [`RecoveryMachine`], feeds
//! it events and executes the commands it returns against the world.
//!
//! Commands run in order, on the driver thread, blocking, except resumes: each
//! one runs on a short-lived worker thread (the machine bounds how many are in
//! flight) and its outcome comes back through the driver's own channel as an
//! [`Event::ResumeResult`]. Events that arrive meanwhile wait in the channel.
//! Any other command's answer (a headroom sample, a started server) is fed
//! straight back to the machine in the same turn.
//!
//! Every resume worker is tracked in [`ResumeThreads`]. Before a server start or
//! a reconcile the driver waits (at most [`DRAIN_BOUND`]) for the workers of the
//! previous run to end, so none of them still works against the server being
//! replaced; events that arrive during that wait are read after it. Before a
//! server start's wait it first has the executor stop them
//! ([`Executor::stop_resumes`]), so the wait ends as soon as each reaches its next
//! step.
//!
//! Before any command of a step runs, the driver publishes the machine's phase,
//! in-flight, queued and settled keys into the gate cell and refreshes the cached payload, so the
//! gate already admits a resume when the executor launches it.
//!
//! The host owns the gate that reads the published [`GateView`], the executor
//! (the server, the sessions, notifications) and the [`Recorder`] for the
//! lifecycle log; the rest of the host talks to the driver through a
//! [`RecoveryHandle`] built by [`controller`].

use std::collections::{HashSet, VecDeque};
use std::panic::{self, AssertUnwindSafe};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, Condvar, Mutex, RwLock};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use keitora_probe_counters::{Gauge, Registry};

use crate::headroom::HeadroomSnapshot;
use crate::locks::lock;
use crate::server::{DeathEvent, Generation, ReconcileOutcome, ServerInstance, ServerStartHow};
use crate::session::SessionKey;

use super::machine::{
    render, Command, Event, Observation, Phase, RecoveryMachine, RecoveryParams, ResumeMode,
    ResumeOutcomeKind,
};
use super::payload::RecoveryPayload;

/// The stamp a move into `to` takes: `recovery_resuming` when resumes may start and
/// `recovery_healthy` when an episode is over. Every such move is stamped; a reader of the
/// stamps takes the first `recovery_resuming` and the last `recovery_healthy` after it.
fn phase_stamp(to: Phase) -> Option<&'static str> {
    match to {
        Phase::Resuming => Some("recovery_resuming"),
        Phase::Healthy => Some("recovery_healthy"),
        _ => None,
    }
}

/// How one resume ended, as the runner saw it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ResumeReport {
    pub outcome: ResumeOutcomeKind,
    /// The resume timed out (its agent did not start): evidence that the
    /// machine is overloaded. A launch that fell back to a weaker decision and
    /// came up is not.
    pub load_related: bool,
}

/// Runs one session's resume. Called on a worker thread, so several may run at
/// once (never two for the same key: the machine holds one entry per key).
pub trait ResumeRunner: Send + Sync + 'static {
    /// `None`: skipped, because the generation moved on before the resume
    /// touched anything (a death or restart superseded it).
    fn resume(
        &self,
        key: &SessionKey,
        generation: Generation,
        mode: ResumeMode,
    ) -> Option<ResumeReport>;
}

/// Where the driver runs a resume.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ResumeDispatch {
    /// On a `herdr-resume` worker thread; the outcome is sent on the driver's
    /// channel.
    Threads,
    /// On the driver thread, the outcome fed back in the same turn (tests).
    Inline,
}

/// Everything the driver does to the world. Implementations never send events
/// to the machine themselves: answers come back as return values (a threaded
/// resume's through the driver's channel, see [`ResumeDispatch`]).
pub trait Executor: Send {
    fn sample_headroom(&mut self) -> Option<HeadroomSnapshot>;
    /// Make every resume still running stop at its next step (the host moves its
    /// server generation on): called before a server start waits for the resume
    /// workers, so a user restart accepted with resumes still on their threads
    /// (waiting for memory, or paused) doesn't wait out the drain bound while
    /// they keep launching on the server about to be replaced. Never blocks.
    fn stop_resumes(&mut self);
    /// Start the server (stopping the running one first when `stop_first`) and
    /// wait until it answers.
    fn start_server(
        &mut self,
        stop_first: bool,
        how: ServerStartHow,
    ) -> Result<ServerInstance, String>;
    fn reconcile(
        &mut self,
        generation: Generation,
        observed: ServerInstance,
    ) -> Result<ReconcileOutcome, String>;
    /// The runner every resume goes through.
    fn resume_runner(&self) -> Arc<dyn ResumeRunner>;
    /// Show an OS notification.
    fn notify(&mut self, title: &str, body: &str);
    /// Push `daemon://recovery`.
    fn emit(&mut self, payload: &RecoveryPayload);
}

/// Where the driver writes its lifecycle records (phase changes and the timing
/// of a recovery that resumed sessions).
pub trait Recorder: Send {
    /// The machine moved from phase `from` to `to` (snake_case phase names).
    fn phase(&self, from: &'static str, to: &'static str, reason: String);
    /// How long a recovery that resumed sessions took, once it is healthy.
    fn timing(&self, sustain_ms: u64, resume_ms: u64, sessions: u32, failed: u32, final_cap: u32);
}

/// Records nothing (tests and hosts without a lifecycle log).
pub struct NoopRecorder;

impl Recorder for NoopRecorder {
    fn phase(&self, _from: &'static str, _to: &'static str, _reason: String) {}
    fn timing(
        &self,
        _sustain_ms: u64,
        _resume_ms: u64,
        _sessions: u32,
        _failed: u32,
        _final_cap: u32,
    ) {
    }
}

/// What a gate needs from the machine: the phase, the keys whose resume the
/// driver is running, the keys still waiting for theirs (queued or suspended),
/// and the keys whose resume already succeeded.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GateView {
    pub phase: Phase,
    pub inflight: HashSet<SessionKey>,
    pub queued: HashSet<SessionKey>,
    pub settled: HashSet<SessionKey>,
}

impl Default for GateView {
    fn default() -> Self {
        GateView {
            phase: Phase::Healthy,
            inflight: HashSet::new(),
            queued: HashSet::new(),
            settled: HashSet::new(),
        }
    }
}

/// How long a server start or a reconcile waits for the resume workers still
/// running before it goes ahead anyway.
pub const DRAIN_BOUND: Duration = Duration::from_secs(10);

/// The resume workers still running, each as the attempt it runs and its key.
/// Shared by the driver (which adds a worker before spawning it and waits for
/// them to end) and the [`RecoveryHandle`] (so the host can wait at shutdown).
#[derive(Clone, Default)]
pub struct ResumeThreads(Arc<ThreadsInner>);

#[derive(Default)]
struct ThreadsInner {
    running: Mutex<Vec<(u64, SessionKey)>>,
    /// Notified whenever a worker ends.
    ended: Condvar,
    /// How many callers are inside [`ResumeThreads::wait_idle`] (tests wait on it).
    #[cfg(test)]
    waiting: std::sync::atomic::AtomicUsize,
}

impl ResumeThreads {
    /// How many resume workers are running.
    pub fn count(&self) -> usize {
        lock(&self.0.running).len()
    }

    /// The keys of the resume workers running, oldest first.
    pub fn running_keys(&self) -> Vec<SessionKey> {
        lock(&self.0.running)
            .iter()
            .map(|(_, k)| k.clone())
            .collect()
    }

    /// Wait until no resume worker runs, at most `bound`. `false`: some still
    /// ran when the bound passed.
    pub fn wait_idle(&self, bound: Duration) -> bool {
        #[cfg(test)]
        let _waiting = WaitingMark::new(&self.0.waiting);
        let running = lock(&self.0.running);
        let (running, _) = self
            .0
            .ended
            .wait_timeout_while(running, bound, |r| !r.is_empty())
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        running.is_empty()
    }

    /// Add the worker for `attempt` of `key`; it counts as running until the
    /// returned mark drops.
    fn enter(&self, attempt: u64, key: SessionKey) -> RunningMark {
        lock(&self.0.running).push((attempt, key));
        RunningMark {
            threads: self.clone(),
            attempt,
        }
    }

    /// How many callers wait in [`Self::wait_idle`] right now.
    #[cfg(test)]
    fn waiting(&self) -> usize {
        self.0.waiting.load(std::sync::atomic::Ordering::SeqCst)
    }
}

/// One running resume worker; dropping it (when the worker ends, sent a result
/// or not, or unwinds) removes the worker and wakes whoever waits for idle.
struct RunningMark {
    threads: ResumeThreads,
    attempt: u64,
}

impl Drop for RunningMark {
    fn drop(&mut self) {
        let inner = &self.threads.0;
        let mut running = lock(&inner.running);
        if let Some(i) = running.iter().position(|(a, _)| *a == self.attempt) {
            running.remove(i);
        }
        drop(running);
        inner.ended.notify_all();
    }
}

/// Counts one caller inside [`ResumeThreads::wait_idle`] while it lives.
#[cfg(test)]
struct WaitingMark<'a>(&'a std::sync::atomic::AtomicUsize);

#[cfg(test)]
impl<'a> WaitingMark<'a> {
    fn new(n: &'a std::sync::atomic::AtomicUsize) -> Self {
        n.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        WaitingMark(n)
    }
}

#[cfg(test)]
impl Drop for WaitingMark<'_> {
    fn drop(&mut self) {
        self.0.fetch_sub(1, std::sync::atomic::Ordering::SeqCst);
    }
}

/// The clock the driver reads; injected so tests control time.
pub type Clock = Box<dyn Fn() -> Instant + Send>;

/// The machine plus the world it drives.
pub struct Driver {
    machine: RecoveryMachine,
    exec: Box<dyn Executor>,
    recorder: Box<dyn Recorder>,
    runner: Arc<dyn ResumeRunner>,
    view: Arc<RwLock<GateView>>,
    cache: Arc<RwLock<RecoveryPayload>>,
    clock: Clock,
    /// Where resume workers send their outcome (the driver's own channel).
    tx: Sender<Event>,
    dispatch: ResumeDispatch,
    /// The resume workers running.
    threads: ResumeThreads,
    /// How long a server start or a reconcile waits for them.
    drain_bound: Duration,
    /// Where the driver's gauges go: a test's own registry, else the
    /// process-wide one.
    gauges: Option<Arc<Registry>>,
}

impl Driver {
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        machine: RecoveryMachine,
        exec: Box<dyn Executor>,
        recorder: Box<dyn Recorder>,
        view: Arc<RwLock<GateView>>,
        cache: Arc<RwLock<RecoveryPayload>>,
        clock: Clock,
        tx: Sender<Event>,
        dispatch: ResumeDispatch,
        threads: ResumeThreads,
    ) -> Self {
        let runner = exec.resume_runner();
        Driver {
            machine,
            exec,
            recorder,
            runner,
            view,
            cache,
            clock,
            tx,
            dispatch,
            threads,
            drain_bound: DRAIN_BOUND,
            gauges: None,
        }
    }

    /// Wait at most `bound` for old resume workers before a start or reconcile
    /// (tests use a short one).
    #[cfg(any(test, feature = "test-support"))]
    pub fn with_drain_bound(mut self, bound: Duration) -> Self {
        self.drain_bound = bound;
        self
    }

    /// Record the driver's gauges into `registry` instead of the process-wide one.
    #[cfg(any(test, feature = "test-support"))]
    pub fn with_gauges(mut self, registry: Arc<Registry>) -> Self {
        self.gauges = Some(registry);
        self
    }

    /// Wait (at most the drain bound) for the resume workers still running; past
    /// the bound go ahead and log the keys still running. A straggler stops at
    /// its next generation check.
    fn drain(&self) {
        if !self.threads.wait_idle(self.drain_bound) {
            let keys: Vec<String> = self
                .threads
                .running_keys()
                .iter()
                .map(ToString::to_string)
                .collect();
            log::warn!(
                "herdr: resumes still running after {:?}, going ahead: {}",
                self.drain_bound,
                keys.join(", ")
            );
        }
    }

    fn set_max(&self, g: Gauge, v: u64) {
        match &self.gauges {
            Some(r) => r.set_max(g, v),
            None => keitora_probe_counters::set_max(g, v),
        }
    }

    /// How long to wait for the next event before the machine's next timer is
    /// due (`None`: no timer, wait indefinitely).
    pub fn timeout(&self) -> Option<Duration> {
        let now = (self.clock)();
        self.machine
            .next_deadline()
            .map(|d| d.saturating_duration_since(now))
    }

    /// Feed one event and run everything that follows from it. A panic anywhere
    /// in that turn pauses recovery instead of killing the driver (a dead driver
    /// would leave the gate stuck in whatever phase it last published).
    pub fn feed(&mut self, ev: Event) {
        if panic::catch_unwind(AssertUnwindSafe(|| self.process(ev))).is_ok() {
            return;
        }
        log::error!("herdr: the recovery driver failed; pausing recovery");
        if panic::catch_unwind(AssertUnwindSafe(|| self.process(Event::DriverFault))).is_err() {
            log::error!("herdr: the recovery driver failed again while pausing");
        }
    }

    fn process(&mut self, ev: Event) {
        let mut queue = VecDeque::new();
        self.step_into(ev, &mut queue);
        while let Some(cmd) = queue.pop_front() {
            if let Some(answer) = self.execute(cmd) {
                self.step_into(answer, &mut queue);
            }
        }
    }

    /// Step the machine, publish its view, and queue its commands.
    fn step_into(&mut self, ev: Event, queue: &mut VecDeque<Command>) {
        let now = (self.clock)();
        let cmds = self.machine.step(ev, now);
        self.publish();
        for cmd in cmds {
            if cmd == Command::EmitRecovery {
                // Emitted with this step's payload, before any slow command
                // queued ahead of it runs: every phase reaches the frontend.
                self.execute(cmd);
            } else {
                queue.push_back(cmd);
            }
        }
    }

    fn publish(&self) {
        let view = GateView {
            phase: self.machine.phase(),
            inflight: self.machine.inflight().clone(),
            queued: self.machine.queued(),
            settled: self.machine.settled().clone(),
        };
        let payload = self.machine.snapshot();
        // The payload first: whoever sees the gate move also reads the new payload.
        if let Ok(mut c) = self.cache.write() {
            *c = payload;
        }
        if let Ok(mut v) = self.view.write() {
            *v = view;
        }
    }

    /// Run one command; `Some` is the answer to feed back.
    fn execute(&mut self, cmd: Command) -> Option<Event> {
        match cmd {
            Command::SampleHeadroom => Some(Event::HeadroomTick(self.exec.sample_headroom())),
            Command::StartServer { stop_first, how } => {
                self.exec.stop_resumes();
                self.drain();
                Some(match self.exec.start_server(stop_first, how) {
                    Ok(instance) => Event::ServerStarted(instance),
                    Err(e) => Event::ServerStartFailed(e),
                })
            }
            Command::Reconcile {
                generation,
                observed,
            } => {
                self.drain();
                Some(Event::ReconcileDone(
                    self.exec.reconcile(generation, observed),
                ))
            }
            Command::Resume {
                key,
                generation,
                mode,
                attempt,
            } => match self.dispatch {
                ResumeDispatch::Inline => run_resume(&*self.runner, key, generation, mode, attempt),
                ResumeDispatch::Threads => self.spawn_resume(key, generation, mode, attempt),
            },
            Command::Notify(kind) => {
                let (title, body) = render(&kind);
                self.exec.notify(&title, &body);
                None
            }
            Command::EmitRecovery => {
                let payload = self.cache.read().map(|c| c.clone()).ok();
                if let Some(payload) = payload {
                    self.exec.emit(&payload);
                }
                None
            }
            Command::Record { from, to, reason } => {
                self.recorder.phase(from.as_str(), to.as_str(), reason);
                if let Some(name) = phase_stamp(to) {
                    keitora_probe_counters::stamps::stamp(name);
                }
                None
            }
            Command::RecordTiming {
                sustain_ms,
                resume_ms,
                sessions,
                failed,
                final_cap,
            } => {
                self.recorder
                    .timing(sustain_ms, resume_ms, sessions, failed, final_cap);
                self.set_max(Gauge::RecoveryFinalCap, u64::from(final_cap));
                None
            }
        }
    }

    /// Run one resume on a worker thread that sends its outcome (tagged with
    /// `attempt`) on the driver's channel; nothing to feed back now. The worker
    /// counts in [`ResumeThreads`] from before it is spawned until it ends. A
    /// worker that cannot be started fails the resume at once.
    fn spawn_resume(
        &self,
        key: SessionKey,
        generation: Generation,
        mode: ResumeMode,
        attempt: u64,
    ) -> Option<Event> {
        let runner = Arc::clone(&self.runner);
        let tx = self.tx.clone();
        let worker_key = key.clone();
        // Moved into the worker: dropped when it ends, however it ends (or with
        // the closure, when the thread cannot be started).
        let mark = self.threads.enter(attempt, key.clone());
        let spawned = std::thread::Builder::new()
            .name("herdr-resume".into())
            .spawn(move || {
                let _mark = mark;
                if let Some(ev) = run_resume(&*runner, worker_key, generation, mode, attempt) {
                    // A driver that is gone no longer wants the outcome.
                    let _ = tx.send(ev);
                }
            });
        match spawned {
            Ok(_) => None,
            Err(e) => {
                log::error!("herdr: could not start a resume worker for {key}: {e}");
                Some(Event::ResumeResult {
                    key,
                    generation,
                    attempt,
                    outcome: ResumeOutcomeKind::Failed(format!("could not start the resume: {e}")),
                    load_related: false,
                })
            }
        }
    }

    /// Drive until `recv` returns `None` or [`Event::Shutdown`]. `recv` gets
    /// the wait before the next timer (`None` = no timer) and answers an
    /// event, [`Event::TimerFired`] when that wait ran out, or `None` to stop.
    pub fn run_with(mut self, mut recv: impl FnMut(Option<Duration>) -> Option<Event>) {
        while let Some(ev) = recv(self.timeout()) {
            if matches!(ev, Event::Shutdown) {
                break;
            }
            self.feed(ev);
        }
    }

    /// Drive from `rx` until [`Event::Shutdown`] or every sender is gone. The
    /// driver holds a sender itself (for its resume workers), so a shutdown is
    /// what normally ends it.
    pub fn run(self, rx: Receiver<Event>) {
        self.run_with(|timeout| match timeout {
            None => rx.recv().ok(),
            Some(t) => match rx.recv_timeout(t) {
                Ok(ev) => Some(ev),
                Err(RecvTimeoutError::Timeout) => Some(Event::TimerFired),
                Err(RecvTimeoutError::Disconnected) => None,
            },
        });
    }

    /// The machine, for tests that look at its state between events.
    #[cfg(any(test, feature = "test-support"))]
    pub fn machine(&self) -> &RecoveryMachine {
        &self.machine
    }
}

/// Run one resume through `runner` and turn its report into the machine's
/// answer, tagged with the `attempt` the machine started (`None`: skipped,
/// nothing to answer). A panicking runner fails the resume instead of taking
/// the worker (or the driver) down with it.
fn run_resume(
    runner: &dyn ResumeRunner,
    key: SessionKey,
    generation: Generation,
    mode: ResumeMode,
    attempt: u64,
) -> Option<Event> {
    let ran = panic::catch_unwind(AssertUnwindSafe(|| runner.resume(&key, generation, mode)));
    let report = match ran {
        Ok(report) => report?,
        Err(_) => {
            log::error!("herdr: resuming {key} panicked");
            ResumeReport {
                outcome: ResumeOutcomeKind::Failed("resume panicked".into()),
                load_related: false,
            }
        }
    };
    Some(Event::ResumeResult {
        key,
        generation,
        attempt,
        outcome: report.outcome,
        load_related: report.load_related,
    })
}

/// Reads the payload the recovery driver last published. Unlike a
/// [`RecoveryHandle`] it cannot send the driver anything, so the driver's own
/// executor can hold one without keeping the driver alive.
#[derive(Clone)]
pub struct PayloadReader {
    cache: Arc<RwLock<RecoveryPayload>>,
}

impl PayloadReader {
    /// The payload the driver last published.
    pub fn snapshot(&self) -> RecoveryPayload {
        self.cache
            .read()
            .map(|c| c.clone())
            .unwrap_or_else(|_| RecoveryPayload::healthy())
    }
}

/// Talks to the recovery driver from any thread. Every method is non-blocking;
/// a driver that is gone just drops the event.
#[derive(Clone)]
pub struct RecoveryHandle {
    tx: Sender<Event>,
    cache: Arc<RwLock<RecoveryPayload>>,
    threads: ResumeThreads,
}

impl RecoveryHandle {
    fn send(&self, ev: Event) {
        let _ = self.tx.send(ev);
    }

    /// The server died; `generation` is the value after the backend bumped it.
    pub fn death(&self, ev: DeathEvent, generation: Generation) {
        self.send(Event::Death { ev, generation });
    }

    pub fn boot_recovery(
        &self,
        generation: Generation,
        live: Option<ServerInstance>,
        bypass_gate: bool,
        owed: u32,
    ) {
        self.send(Event::BootRecovery {
            generation,
            live,
            bypass_gate,
            owed,
        });
    }

    pub fn user_restart(&self, generation: Generation) {
        self.send(Event::UserRestart { generation });
    }

    pub fn explicit_stop(&self) {
        self.send(Event::ExplicitStop);
    }

    /// Stop the driver (the backend is going away). Resume workers still
    /// running finish on their own; their results go nowhere.
    pub fn shutdown(&self) {
        self.send(Event::Shutdown);
    }

    pub fn resume_now(&self) {
        self.send(Event::UserResumeNow);
    }

    pub fn focus(&self, key: &SessionKey) {
        self.send(Event::UserFocus(key.clone()));
    }

    /// The person launched `key` themselves: recovery drops it from its queue
    /// (unless its resume already runs) and counts it settled.
    pub fn user_took(&self, key: &SessionKey) {
        self.send(Event::UserTook(key.clone()));
    }

    /// The resume workers the driver still has running.
    pub fn resume_threads(&self) -> &ResumeThreads {
        &self.threads
    }

    /// Ask the driver to start `key` fresh in its own slot. `false` (and nothing
    /// sent) when recovery holds no entry for `key` that is not already being
    /// resumed: the caller then starts it fresh the ordinary way.
    pub fn start_fresh(&self, key: &SessionKey) -> bool {
        let queued = self
            .cache
            .read()
            .map(|c| {
                c.queue.iter().any(|i| {
                    i.project == key.project && i.worktree == key.worktree && i.state != "resuming"
                })
            })
            .unwrap_or(false);
        if queued {
            self.send(Event::UserStartFresh(key.clone()));
        }
        queued
    }

    pub fn cancel(&self, key: &SessionKey) {
        self.send(Event::Cancel(key.clone()));
    }

    pub fn cancel_project(&self, project: &str) {
        self.send(Event::CancelProject(project.to_string()));
    }

    pub fn observe(&self, obs: &[Observation]) {
        self.send(Event::Observed(obs.to_vec()));
    }

    /// Hold `key` out of the resume queue until the guard drops.
    pub fn transfer_lock(&self, key: &SessionKey) -> TransferGuard {
        self.send(Event::TransferLock(key.clone(), true));
        TransferGuard {
            tx: self.tx.clone(),
            key: key.clone(),
        }
    }

    /// The payload the driver last published.
    pub fn snapshot(&self) -> RecoveryPayload {
        self.reader().snapshot()
    }

    /// The generation of the payload the driver last published, without copying it.
    pub fn generation(&self) -> u64 {
        self.cache
            .read()
            .map_or(RecoveryPayload::healthy().generation, |c| c.generation)
    }

    /// A reader of the published payload that sends the driver nothing.
    pub fn reader(&self) -> PayloadReader {
        PayloadReader {
            cache: Arc::clone(&self.cache),
        }
    }
}

/// A handle with no driver behind it, and the events it sends (tests that
/// check what a caller tells the controller).
#[cfg(any(test, feature = "test-support"))]
pub fn recording_handle() -> (RecoveryHandle, Receiver<Event>) {
    let (handle, _view, parked) = controller(RecoveryParams::default(), Box::new(NoopRecorder));
    (handle, parked.rx)
}

/// Keeps a session out of the resume queue while a transfer rewrites it;
/// releases it on drop.
pub struct TransferGuard {
    tx: Sender<Event>,
    key: SessionKey,
}

impl Drop for TransferGuard {
    fn drop(&mut self) {
        let _ = self.tx.send(Event::TransferLock(self.key.clone(), false));
    }
}

/// The driver's side, built before the host starts and spawned by it.
pub struct Parked {
    machine: RecoveryMachine,
    recorder: Box<dyn Recorder>,
    rx: Receiver<Event>,
    /// The controller's sender, for the driver's resume workers.
    tx: Sender<Event>,
    view: Arc<RwLock<GateView>>,
    cache: Arc<RwLock<RecoveryPayload>>,
    dispatch: ResumeDispatch,
    threads: ResumeThreads,
}

impl Parked {
    /// Where the spawned driver runs its resumes. The default is
    /// [`ResumeDispatch::Threads`]; a host's unit tests choose
    /// [`ResumeDispatch::Inline`] so their fake call logs stay deterministic
    /// (the driver's own tests cover the worker threads).
    pub fn with_dispatch(mut self, dispatch: ResumeDispatch) -> Self {
        self.dispatch = dispatch;
        self
    }

    /// Run the driver on its own `herdr-recovery` thread over `exec`; it ends
    /// on [`RecoveryHandle::shutdown`].
    pub fn spawn(self, exec: Box<dyn Executor>) -> std::io::Result<JoinHandle<()>> {
        let driver = Driver::new(
            self.machine,
            exec,
            self.recorder,
            self.view,
            self.cache,
            Box::new(Instant::now),
            self.tx,
            self.dispatch,
            self.threads,
        );
        let rx = self.rx;
        std::thread::Builder::new()
            .name("herdr-recovery".into())
            .spawn(move || driver.run(rx))
    }
}

/// A recovery controller: the handle, the gate view the driver publishes, and
/// the driver waiting to be spawned. The driver writes its lifecycle records to
/// `recorder`.
pub fn controller(
    params: RecoveryParams,
    recorder: Box<dyn Recorder>,
) -> (RecoveryHandle, Arc<RwLock<GateView>>, Parked) {
    let (tx, rx) = mpsc::channel();
    let view = Arc::new(RwLock::new(GateView::default()));
    let cache = Arc::new(RwLock::new(RecoveryPayload::healthy()));
    let threads = ResumeThreads::default();
    let handle = RecoveryHandle {
        tx: tx.clone(),
        cache: Arc::clone(&cache),
        threads: threads.clone(),
    };
    let parked = Parked {
        machine: RecoveryMachine::new(params, Instant::now()),
        recorder,
        rx,
        tx,
        view: Arc::clone(&view),
        cache,
        dispatch: ResumeDispatch::Threads,
        threads,
    };
    (handle, view, parked)
}

#[cfg(test)]
mod tests {
    use super::super::payload::QueueItem;
    use super::*;
    use crate::headroom::MIB;
    use crate::server::DeathSource;
    use std::collections::HashSet;
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
    use std::sync::Mutex;
    use std::time::SystemTime;

    #[test]
    fn only_resuming_and_healthy_moves_are_stamped() {
        assert_eq!(phase_stamp(Phase::Resuming), Some("recovery_resuming"));
        assert_eq!(phase_stamp(Phase::Healthy), Some("recovery_healthy"));
        for p in [
            Phase::Down,
            Phase::AwaitHeadroom,
            Phase::Restarting,
            Phase::Reconciling,
            Phase::Paused,
        ] {
            assert_eq!(phase_stamp(p), None, "{p:?}");
        }
    }

    /// Every notification shown, as `(title, body)`.
    #[derive(Default)]
    struct RecordingNotifier(Mutex<Vec<(String, String)>>);

    impl RecordingNotifier {
        fn notify(&self, title: &str, body: &str) {
            self.0
                .lock()
                .unwrap()
                .push((title.to_string(), body.to_string()));
        }
    }

    impl RecordingNotifier {
        fn titles(&self) -> Vec<String> {
            self.0
                .lock()
                .unwrap()
                .iter()
                .map(|(t, _)| t.clone())
                .collect()
        }
    }

    /// What the scripted executor was asked, in order.
    #[derive(Clone, Debug, PartialEq)]
    enum Call {
        Sample,
        Start(bool),
        Reconcile(Generation),
        Resume(SessionKey, ResumeMode),
        Notify(String),
        Emit(Phase),
    }

    /// How the scripted runner answers a resume.
    #[derive(Clone, Copy, Debug, PartialEq)]
    enum Behaviour {
        /// The session comes back.
        Resume,
        /// The generation moved on: skipped, nothing reported.
        Skip,
        /// The runner panics.
        Panic,
        /// The resume fails.
        Fail,
        /// The runner says it entered, then waits for the gate to open, then
        /// resumes the session.
        Hold,
    }

    /// Holds [`Behaviour::Hold`] resumes until opened, and tells who entered.
    struct Gate {
        open: Mutex<bool>,
        opened: std::sync::Condvar,
        entered: Mutex<Sender<SessionKey>>,
    }

    impl Gate {
        fn new() -> (Gate, Receiver<SessionKey>) {
            let (tx, rx) = std::sync::mpsc::channel();
            let gate = Gate {
                open: Mutex::new(false),
                opened: std::sync::Condvar::new(),
                entered: Mutex::new(tx),
            };
            (gate, rx)
        }

        fn pass(&self, key: &SessionKey) {
            let _ = self.entered.lock().unwrap().send(key.clone());
            let open = self.open.lock().unwrap();
            let _open = self.opened.wait_while(open, |o| !*o).unwrap();
        }

        fn release(&self) {
            *self.open.lock().unwrap() = true;
            self.opened.notify_all();
        }
    }

    /// A gate's refusal of the driver's own resume.
    #[derive(Clone, Copy, Debug, PartialEq)]
    struct Refused;

    /// The gate rule for the driver's own resume of `key` (a host's gate over
    /// the published view applies the same rule): admitted when healthy, or
    /// while resuming with `key` in flight.
    fn admits(view: &GateView, key: &SessionKey) -> Result<(), Refused> {
        match view.phase {
            Phase::Healthy => Ok(()),
            Phase::Resuming if view.inflight.contains(key) => Ok(()),
            _ => Err(Refused),
        }
    }

    /// One lifecycle record the driver wrote.
    #[derive(Clone, Debug, PartialEq)]
    enum Rec {
        Phase(&'static str, &'static str),
        Timing {
            sustain_ms: u64,
            resume_ms: u64,
            sessions: u32,
            failed: u32,
            final_cap: u32,
        },
    }

    /// Keeps every lifecycle record in order.
    struct RecordingRecorder(Arc<Mutex<Vec<Rec>>>);

    impl Recorder for RecordingRecorder {
        fn phase(&self, from: &'static str, to: &'static str, _reason: String) {
            self.0.lock().unwrap().push(Rec::Phase(from, to));
        }
        fn timing(
            &self,
            sustain_ms: u64,
            resume_ms: u64,
            sessions: u32,
            failed: u32,
            final_cap: u32,
        ) {
            self.0.lock().unwrap().push(Rec::Timing {
                sustain_ms,
                resume_ms,
                sessions,
                failed,
                final_cap,
            });
        }
    }

    /// The scripted resume runner; records each resume and the gate's answer
    /// for its key at that moment.
    struct FakeRunner {
        calls: Arc<Mutex<Vec<Call>>>,
        view: Arc<RwLock<GateView>>,
        admitted: Arc<Mutex<Vec<Result<(), Refused>>>>,
        behaviour: Mutex<Behaviour>,
        gate: Gate,
    }

    impl ResumeRunner for FakeRunner {
        fn resume(
            &self,
            key: &SessionKey,
            _generation: Generation,
            mode: ResumeMode,
        ) -> Option<ResumeReport> {
            self.calls
                .lock()
                .unwrap()
                .push(Call::Resume(key.clone(), mode));
            let behaviour = *self.behaviour.lock().unwrap();
            match behaviour {
                Behaviour::Resume => {}
                Behaviour::Skip => return None,
                Behaviour::Panic => panic!("resume blew up"),
                Behaviour::Fail => {
                    return Some(ResumeReport {
                        outcome: ResumeOutcomeKind::Failed("no pane".into()),
                        load_related: false,
                    })
                }
                Behaviour::Hold => self.gate.pass(key),
            }
            let admitted = admits(&self.view.read().unwrap(), key);
            self.admitted.lock().unwrap().push(admitted);
            Some(ResumeReport {
                outcome: ResumeOutcomeKind::Resumed,
                load_related: false,
            })
        }
    }

    /// A scripted world. Answers default to: ample memory, servers that start
    /// with increasing pids, a reconcile owing `to_resume`, resumes that work.
    struct FakeExecutor {
        calls: Arc<Mutex<Vec<Call>>>,
        headroom: VecDeque<Option<HeadroomSnapshot>>,
        to_resume: Vec<SessionKey>,
        pid: u32,
        notifier: Arc<RecordingNotifier>,
        runner: Arc<FakeRunner>,
        panic_on_reconcile: bool,
        /// Times the driver asked the resumes to stop.
        resume_stops: Arc<AtomicUsize>,
        /// Whether a stop lets every held resume go (as a host's moved generation
        /// stops a resume at its next step).
        stop_releases: Arc<AtomicBool>,
    }

    impl Executor for FakeExecutor {
        fn sample_headroom(&mut self) -> Option<HeadroomSnapshot> {
            self.calls.lock().unwrap().push(Call::Sample);
            self.headroom.pop_front().unwrap_or(Some(ample()))
        }
        fn stop_resumes(&mut self) {
            self.resume_stops.fetch_add(1, Ordering::SeqCst);
            if self.stop_releases.load(Ordering::SeqCst) {
                self.runner.gate.release();
            }
        }
        fn start_server(
            &mut self,
            stop_first: bool,
            _how: ServerStartHow,
        ) -> Result<ServerInstance, String> {
            self.calls.lock().unwrap().push(Call::Start(stop_first));
            self.pid += 1;
            Ok(inst(self.pid))
        }
        fn reconcile(
            &mut self,
            generation: Generation,
            _observed: ServerInstance,
        ) -> Result<ReconcileOutcome, String> {
            self.calls.lock().unwrap().push(Call::Reconcile(generation));
            if self.panic_on_reconcile {
                self.panic_on_reconcile = false;
                panic!("reconcile blew up");
            }
            Ok(ReconcileOutcome::NewGeneration {
                to_resume: self.to_resume.clone(),
            })
        }
        fn resume_runner(&self) -> Arc<dyn ResumeRunner> {
            Arc::clone(&self.runner) as Arc<dyn ResumeRunner>
        }
        fn notify(&mut self, title: &str, body: &str) {
            self.calls
                .lock()
                .unwrap()
                .push(Call::Notify(title.to_string()));
            self.notifier.notify(title, body);
        }
        fn emit(&mut self, payload: &RecoveryPayload) {
            self.calls.lock().unwrap().push(Call::Emit(payload.phase));
        }
    }

    fn ample() -> HeadroomSnapshot {
        HeadroomSnapshot {
            commit_avail: 64 * 1024 * MIB,
            phys_avail: 64 * 1024 * MIB,
            pressure: None,
        }
    }

    fn low() -> HeadroomSnapshot {
        HeadroomSnapshot {
            commit_avail: 1024 * MIB,
            phys_avail: 64 * 1024 * MIB,
            pressure: None,
        }
    }

    fn inst(pid: u32) -> ServerInstance {
        ServerInstance {
            pid,
            start_time: u64::from(pid),
        }
    }

    fn key(w: &str) -> SessionKey {
        SessionKey {
            project: "p".into(),
            worktree: w.into(),
        }
    }

    fn death_of(pid: u32) -> DeathEvent {
        DeathEvent {
            exit_code: Some(-1073740791),
            signal: None,
            source: DeathSource::Child,
            uptime: Duration::from_secs(3600),
            headroom_at_death: None,
            instance: inst(pid),
            detected_at: SystemTime::UNIX_EPOCH,
        }
    }

    /// A driver over a scripted executor with a hand-moved clock.
    struct Rig {
        driver: Driver,
        now: Arc<Mutex<Instant>>,
        base: Instant,
        calls: Arc<Mutex<Vec<Call>>>,
        notifier: Arc<RecordingNotifier>,
        view: Arc<RwLock<GateView>>,
        cache: Arc<RwLock<RecoveryPayload>>,
        admitted: Arc<Mutex<Vec<Result<(), Refused>>>>,
        runner: Arc<FakeRunner>,
        /// Every lifecycle record the driver wrote.
        records: Arc<Mutex<Vec<Rec>>>,
        /// The driver's channel: threaded resume workers send their results here.
        rx: Receiver<Event>,
        /// The resume workers the driver has running.
        threads: ResumeThreads,
        /// Each key a [`Behaviour::Hold`] resume entered with.
        entered: Receiver<SessionKey>,
        /// Times the driver asked the resumes to stop.
        resume_stops: Arc<AtomicUsize>,
        /// Whether a stop lets every held resume go.
        stop_releases: Arc<AtomicBool>,
    }

    fn rig(
        to_resume: Vec<SessionKey>,
        headroom: Vec<Option<HeadroomSnapshot>>,
        panic_on_reconcile: bool,
    ) -> Rig {
        rig_with(
            to_resume,
            headroom,
            panic_on_reconcile,
            ResumeDispatch::Inline,
        )
    }

    fn rig_with(
        to_resume: Vec<SessionKey>,
        headroom: Vec<Option<HeadroomSnapshot>>,
        panic_on_reconcile: bool,
        dispatch: ResumeDispatch,
    ) -> Rig {
        rig_params(
            to_resume,
            headroom,
            panic_on_reconcile,
            dispatch,
            RecoveryParams {
                resume_concurrency: 3,
                ..RecoveryParams::default()
            },
        )
    }

    fn rig_params(
        to_resume: Vec<SessionKey>,
        headroom: Vec<Option<HeadroomSnapshot>>,
        panic_on_reconcile: bool,
        dispatch: ResumeDispatch,
        params: RecoveryParams,
    ) -> Rig {
        let base = Instant::now();
        let now = Arc::new(Mutex::new(base));
        let calls = Arc::new(Mutex::new(Vec::new()));
        let notifier = Arc::new(RecordingNotifier::default());
        let view = Arc::new(RwLock::new(GateView::default()));
        let cache = Arc::new(RwLock::new(RecoveryPayload::healthy()));
        let admitted = Arc::new(Mutex::new(Vec::new()));
        let (gate, entered) = Gate::new();
        let runner = Arc::new(FakeRunner {
            calls: Arc::clone(&calls),
            view: Arc::clone(&view),
            admitted: Arc::clone(&admitted),
            behaviour: Mutex::new(Behaviour::Resume),
            gate,
        });
        let resume_stops = Arc::new(AtomicUsize::new(0));
        let stop_releases = Arc::new(AtomicBool::new(false));
        let exec = FakeExecutor {
            calls: Arc::clone(&calls),
            headroom: headroom.into(),
            to_resume,
            pid: 1,
            notifier: Arc::clone(&notifier),
            runner: Arc::clone(&runner),
            panic_on_reconcile,
            resume_stops: Arc::clone(&resume_stops),
            stop_releases: Arc::clone(&stop_releases),
        };
        let clock_now = Arc::clone(&now);
        let (tx, rx) = std::sync::mpsc::channel();
        let records = Arc::new(Mutex::new(Vec::new()));
        let threads = ResumeThreads::default();
        let driver = Driver::new(
            RecoveryMachine::new(params, base),
            Box::new(exec),
            Box::new(RecordingRecorder(Arc::clone(&records))),
            Arc::clone(&view),
            Arc::clone(&cache),
            Box::new(move || *clock_now.lock().unwrap()),
            tx,
            dispatch,
            threads.clone(),
        );
        Rig {
            driver,
            now,
            base,
            calls,
            notifier,
            view,
            cache,
            admitted,
            runner,
            records,
            rx,
            threads,
            entered,
            resume_stops,
            stop_releases,
        }
    }

    impl Rig {
        fn calls(&self) -> Vec<Call> {
            self.calls.lock().unwrap().clone()
        }

        fn phase(&self) -> Phase {
            self.driver.machine().phase()
        }

        /// Move the clock to the next timer and fire it, until the machine
        /// settles or has no timer left.
        fn settle(&mut self) {
            for _ in 0..1000 {
                if matches!(self.phase(), Phase::Healthy | Phase::Paused) {
                    return;
                }
                let Some(d) = self.driver.machine().next_deadline() else {
                    return;
                };
                {
                    let mut now = self.now.lock().unwrap();
                    if d > *now {
                        *now = d;
                    }
                }
                self.driver.feed(Event::TimerFired);
            }
            panic!("the machine never settled");
        }

        fn observe(&mut self, keys: &[SessionKey]) {
            self.driver.feed(Event::Observed(
                keys.iter()
                    .map(|k| super::super::machine::Observation {
                        key: k.clone(),
                        busy: false,
                    })
                    .collect(),
            ));
        }
    }

    fn without_emits(calls: Vec<Call>) -> Vec<Call> {
        calls
            .into_iter()
            .filter(|c| !matches!(c, Call::Emit(_)))
            .collect()
    }

    #[test]
    fn driver_executes_commands_in_order_and_feeds_results_back() {
        let mut r = rig(vec![key("a"), key("b")], Vec::new(), false);
        r.observe(&[key("a"), key("b")]);
        r.driver.feed(Event::Death {
            ev: death_of(1),
            generation: Generation(2),
        });
        r.settle();
        assert_eq!(r.phase(), Phase::Healthy);
        let calls = without_emits(r.calls());
        // The first death notifies, then waits for a sustained memory pass.
        assert_eq!(calls[0], Call::Notify("herdr stopped".into()));
        let first_start = calls
            .iter()
            .position(|c| matches!(c, Call::Start(_)))
            .expect("a start");
        assert!(first_start > 1);
        assert!(calls[1..first_start].iter().all(|c| *c == Call::Sample));
        assert_eq!(
            calls[first_start..],
            [
                Call::Start(false),
                Call::Reconcile(Generation(2)),
                // One sample admits both: memory covers two at once.
                Call::Sample,
                Call::Resume(key("a"), ResumeMode::Stored),
                Call::Resume(key("b"), ResumeMode::Stored),
                Call::Notify("Sessions resumed".into()),
            ]
        );
        // The last payload emitted reflects the final phase.
        let last_emit = r
            .calls()
            .into_iter()
            .rev()
            .find(|c| matches!(c, Call::Emit(_)));
        assert_eq!(last_emit, Some(Call::Emit(Phase::Healthy)));
    }

    #[test]
    fn sample_headroom_result_is_fed_in_same_turn() {
        let mut r = rig(Vec::new(), vec![Some(low())], false);
        r.driver.feed(Event::Death {
            ev: death_of(1),
            generation: Generation(2),
        });
        // One feed: the death asked for a sample, the failing answer went straight
        // back in and the machine already announced the wait for memory.
        assert_eq!(r.phase(), Phase::AwaitHeadroom);
        assert_eq!(
            without_emits(r.calls()),
            vec![
                Call::Notify("herdr stopped".into()),
                Call::Sample,
                Call::Notify("Waiting for memory".into()),
            ]
        );
    }

    #[test]
    fn panic_in_executor_pauses() {
        let mut r = rig(vec![key("a")], Vec::new(), true);
        r.driver.feed(Event::BootRecovery {
            generation: Generation(1),
            live: Some(inst(5)),
            bypass_gate: false,
            owed: 0,
        });
        assert_eq!(r.phase(), Phase::Paused);
        assert_eq!(r.view.read().unwrap().phase, Phase::Paused);
        assert_eq!(r.cache.read().unwrap().reason_code, Some("internal"));
        // The driver still works afterwards.
        r.driver.feed(Event::UserResumeNow);
        r.settle();
        assert_eq!(r.phase(), Phase::Healthy);
    }

    #[test]
    fn gate_cell_published_before_commands_run() {
        let mut r = rig(vec![key("a"), key("b")], Vec::new(), false);
        r.driver.feed(Event::BootRecovery {
            generation: Generation(1),
            live: Some(inst(5)),
            bypass_gate: false,
            owed: 0,
        });
        r.settle();
        // Each resume ran while the gate already admitted that key.
        assert_eq!(*r.admitted.lock().unwrap(), vec![Ok(()), Ok(())]);
        let view = r.view.read().unwrap();
        assert_eq!(view.phase, Phase::Healthy);
        assert!(view.inflight.is_empty());
        // Both resumed: the published view and payload list them as settled.
        assert_eq!(view.settled, HashSet::from([key("a"), key("b")]));
        let settled: Vec<String> = r
            .cache
            .read()
            .unwrap()
            .settled
            .iter()
            .map(|s| s.worktree.clone())
            .collect();
        assert_eq!(settled, vec!["a", "b"]);
    }

    #[test]
    fn recv_timeout_uses_next_deadline() {
        let r = rig(Vec::new(), vec![Some(low())], false);
        let base = r.base;
        let now = Arc::clone(&r.now);
        let mut waits = Vec::new();
        let mut script: VecDeque<Event> = VecDeque::from([Event::Death {
            ev: death_of(1),
            generation: Generation(2),
        }]);
        let mut fired = 0;
        r.driver.run_with(|timeout| {
            waits.push(timeout);
            if let Some(ev) = script.pop_front() {
                return Some(ev);
            }
            // Wait out the timer once, then stop.
            if fired == 0 {
                fired += 1;
                let t = timeout.expect("a timer while waiting for memory");
                *now.lock().unwrap() += t;
                return Some(Event::TimerFired);
            }
            None
        });
        // Idle and healthy: no timer, wait for an event.
        assert_eq!(waits[0], None);
        // After the failing sample the next check is 5 s away.
        assert_eq!(waits[1], Some(Duration::from_secs(5)));
        // After that check the next gap is 5 s again, measured from the new now.
        assert_eq!(waits[2], Some(Duration::from_secs(5)));
        assert!(*r.now.lock().unwrap() >= base + Duration::from_secs(5));
    }

    #[test]
    fn notifications_once_per_transition_point_and_none_for_user_actions() {
        // A full episode: death -> memory wait -> restart -> resume -> done.
        let mut r = rig(
            vec![key("a")],
            vec![Some(low()), Some(low()), Some(ample())],
            false,
        );
        r.observe(&[key("a")]);
        r.driver.feed(Event::Death {
            ev: death_of(1),
            generation: Generation(2),
        });
        r.settle();
        assert_eq!(r.phase(), Phase::Healthy);
        assert_eq!(
            r.notifier.titles(),
            vec!["herdr stopped", "Waiting for memory", "Sessions resumed"]
        );

        // Three deaths inside the breaker window: exactly one Paused notification.
        let mut r = rig(Vec::new(), Vec::new(), false);
        for (i, pid) in [1u32, 2, 3].into_iter().enumerate() {
            r.driver.feed(Event::Death {
                ev: death_of(pid),
                generation: Generation(i as u64 + 2),
            });
            r.settle();
        }
        assert_eq!(r.phase(), Phase::Paused);
        let titles = r.notifier.titles();
        assert_eq!(
            titles.iter().filter(|t| *t == "Recovery paused").count(),
            1,
            "{titles:?}"
        );

        // A user restart and a boot recovery notify nothing.
        let mut r = rig(Vec::new(), Vec::new(), false);
        r.driver.feed(Event::UserRestart {
            generation: Generation(2),
        });
        r.settle();
        let mut b = rig(Vec::new(), Vec::new(), false);
        b.driver.feed(Event::BootRecovery {
            generation: Generation(1),
            live: None,
            bypass_gate: false,
            owed: 0,
        });
        b.settle();
        assert_eq!(r.phase(), Phase::Healthy);
        assert_eq!(b.phase(), Phase::Healthy);
        assert!(r.notifier.titles().is_empty());
        assert!(b.notifier.titles().is_empty());
    }

    fn boot_live() -> Event {
        Event::BootRecovery {
            generation: Generation(1),
            live: Some(inst(5)),
            bypass_gate: false,
            owed: 0,
        }
    }

    /// Wait for `n` worker results on the driver's channel.
    fn worker_results(r: &Rig, n: usize) -> Vec<Event> {
        (0..n)
            .map(|_| {
                r.rx.recv_timeout(Duration::from_secs(30))
                    .expect("a worker result")
            })
            .collect()
    }

    fn result_keys(results: &[Event]) -> HashSet<SessionKey> {
        results
            .iter()
            .map(|ev| match ev {
                Event::ResumeResult { key, .. } => key.clone(),
                other => panic!("not a resume result: {other:?}"),
            })
            .collect()
    }

    #[test]
    fn threaded_resumes_send_their_results_from_workers() {
        let mut r = rig_with(
            vec![key("a"), key("b")],
            Vec::new(),
            false,
            ResumeDispatch::Threads,
        );
        r.driver.feed(boot_live());
        // Both resumes went to workers; the machine waits for their answers.
        assert_eq!(r.phase(), Phase::Resuming);
        assert_eq!(r.driver.machine().inflight().len(), 2);
        let results = worker_results(&r, 2);
        assert_eq!(result_keys(&results), HashSet::from([key("a"), key("b")]));
        // Each worker hands back the attempt the machine started it with.
        let attempts: HashSet<u64> = results
            .iter()
            .map(|ev| match ev {
                Event::ResumeResult { attempt, .. } => *attempt,
                other => panic!("not a resume result: {other:?}"),
            })
            .collect();
        assert_eq!(attempts, HashSet::from([1, 2]));
        for ev in &results {
            assert!(
                matches!(
                    ev,
                    Event::ResumeResult {
                        generation: Generation(1),
                        outcome: ResumeOutcomeKind::Resumed,
                        load_related: false,
                        ..
                    }
                ),
                "{ev:?}"
            );
        }
        // Each worker ran while the gate admitted its key.
        assert_eq!(*r.admitted.lock().unwrap(), vec![Ok(()), Ok(())]);
        for ev in results {
            r.driver.feed(ev);
        }
        r.settle();
        assert_eq!(r.phase(), Phase::Healthy);
        assert_eq!(
            r.view.read().unwrap().settled,
            HashSet::from([key("a"), key("b")])
        );
    }

    #[test]
    fn a_worker_whose_generation_moved_on_sends_nothing() {
        let r = rig_with(
            vec![key("a"), key("b")],
            Vec::new(),
            false,
            ResumeDispatch::Threads,
        );
        *r.runner.behaviour.lock().unwrap() = Behaviour::Skip;
        let Rig {
            mut driver,
            rx,
            calls,
            ..
        } = r;
        driver.feed(boot_live());
        // Once the driver and every worker are gone the channel disconnects,
        // so this collects everything any worker sent.
        drop(driver);
        let sent: Vec<Event> = rx.iter().collect();
        assert!(sent.is_empty(), "{sent:?}");
        let resumes = calls
            .lock()
            .unwrap()
            .iter()
            .filter(|c| matches!(c, Call::Resume(..)))
            .count();
        assert_eq!(resumes, 2);
    }

    #[test]
    fn a_panicking_worker_reports_failed() {
        let r = rig_with(vec![key("a")], Vec::new(), false, ResumeDispatch::Threads);
        *r.runner.behaviour.lock().unwrap() = Behaviour::Panic;
        let mut r = r;
        r.driver.feed(boot_live());
        let results = worker_results(&r, 1);
        assert_eq!(
            results,
            vec![Event::ResumeResult {
                key: key("a"),
                generation: Generation(1),
                attempt: 1,
                outcome: ResumeOutcomeKind::Failed("resume panicked".into()),
                load_related: false,
            }]
        );
        // The machine takes the failure like any other.
        r.driver.feed(results.into_iter().next().unwrap());
        assert!(r.driver.machine().inflight().is_empty());
    }

    #[test]
    fn an_inline_panicking_runner_fails_the_resume_without_pausing() {
        let mut r = rig(vec![key("a")], Vec::new(), false);
        *r.runner.behaviour.lock().unwrap() = Behaviour::Panic;
        r.driver.feed(boot_live());
        assert_ne!(r.phase(), Phase::Paused);
        assert_eq!(r.driver.machine().snapshot().failed, 1);
    }

    #[test]
    fn shutdown_stops_the_driver() {
        // `run_with`: nothing after the shutdown is processed.
        let r = rig(vec![key("a")], Vec::new(), false);
        let mut script = VecDeque::from([Event::Shutdown, boot_live()]);
        let mut asked = 0;
        r.driver.run_with(|_| {
            asked += 1;
            script.pop_front()
        });
        assert_eq!(asked, 1);
        assert_eq!(script.len(), 1);

        // `run`: the driver holds a sender of its own channel, so only the
        // shutdown ends it.
        let Rig { driver, rx, .. } = rig(Vec::new(), Vec::new(), false);
        let tx = driver.tx.clone();
        let join = std::thread::spawn(move || driver.run(rx));
        tx.send(Event::Shutdown).unwrap();
        join.join().unwrap();
    }

    #[test]
    fn recorder_receives_the_phase_and_timing_records_of_a_crash_episode() {
        let mut r = rig(vec![key("a")], vec![Some(low()), Some(ample())], false);
        r.observe(&[key("a")]);
        r.driver.feed(Event::Death {
            ev: death_of(1),
            generation: Generation(2),
        });
        r.settle();
        assert_eq!(r.phase(), Phase::Healthy);
        let records = r.records.lock().unwrap().clone();
        let phases: Vec<(&str, &str)> = records
            .iter()
            .filter_map(|rec| match rec {
                Rec::Phase(from, to) => Some((*from, *to)),
                Rec::Timing { .. } => None,
            })
            .collect();
        // Every transition, under the machine's own phase names, in order.
        assert_eq!(
            phases,
            vec![
                ("healthy", "down"),
                ("down", "await_headroom"),
                ("await_headroom", "restarting"),
                ("restarting", "reconciling"),
                ("reconciling", "resuming"),
                ("resuming", "healthy"),
            ]
        );
        let timings: Vec<&Rec> = records
            .iter()
            .filter(|rec| matches!(rec, Rec::Timing { .. }))
            .collect();
        // One timing record, once healthy, after the phase records: the memory
        // wait sustained for 90 s on the hand-moved clock, one session resumed.
        assert_eq!(
            timings,
            vec![&Rec::Timing {
                sustain_ms: 90_000,
                resume_ms: 0,
                sessions: 1,
                failed: 0,
                final_cap: 3,
            }]
        );
        assert!(matches!(records.last(), Some(Rec::Timing { .. })));
    }

    fn handle_with(queue: Vec<QueueItem>) -> (RecoveryHandle, Receiver<Event>) {
        let (handle, _view, parked) = controller(RecoveryParams::default(), Box::new(NoopRecorder));
        *handle.cache.write().unwrap() = RecoveryPayload {
            queue,
            ..RecoveryPayload::healthy()
        };
        (handle, parked.rx)
    }

    fn item(w: &str, state: &'static str) -> QueueItem {
        QueueItem {
            project: "p".into(),
            worktree: w.into(),
            state,
        }
    }

    #[test]
    fn start_fresh_only_for_a_waiting_entry() {
        let (h, rx) = handle_with(vec![
            item("inflight", "resuming"),
            item("queued", "queued"),
            item("parked", "suspended"),
        ]);
        assert!(!h.start_fresh(&key("inflight")));
        assert!(!h.start_fresh(&key("unknown")));
        assert!(h.start_fresh(&key("queued")));
        assert!(h.start_fresh(&key("parked")));
        let sent: Vec<Event> = rx.try_iter().collect();
        assert_eq!(
            sent,
            vec![
                Event::UserStartFresh(key("queued")),
                Event::UserStartFresh(key("parked")),
            ]
        );
    }

    #[test]
    fn transfer_guard_locks_then_unlocks_on_drop() {
        let (h, rx) = handle_with(Vec::new());
        let guard = h.transfer_lock(&key("a"));
        assert_eq!(
            rx.try_iter().collect::<Vec<_>>(),
            vec![Event::TransferLock(key("a"), true)]
        );
        drop(guard);
        assert_eq!(
            rx.try_iter().collect::<Vec<_>>(),
            vec![Event::TransferLock(key("a"), false)]
        );
    }

    #[test]
    fn snapshot_reads_the_cache() {
        let (h, _rx) = handle_with(vec![item("a", "queued")]);
        let snap = h.snapshot();
        assert_eq!(snap.queue, vec![item("a", "queued")]);
        assert_eq!(snap.phase, Phase::Healthy);
    }

    #[test]
    fn handle_methods_send_their_events() {
        let (h, rx) = handle_with(Vec::new());
        h.user_restart(Generation(3));
        h.explicit_stop();
        h.resume_now();
        h.focus(&key("a"));
        h.user_took(&key("c"));
        h.cancel(&key("b"));
        h.cancel_project("p");
        h.boot_recovery(Generation(1), None, true, 0);
        h.boot_recovery(Generation(2), None, false, 7);
        h.shutdown();
        assert_eq!(
            rx.try_iter().collect::<Vec<_>>(),
            vec![
                Event::UserRestart {
                    generation: Generation(3)
                },
                Event::ExplicitStop,
                Event::UserResumeNow,
                Event::UserFocus(key("a")),
                Event::UserTook(key("c")),
                Event::Cancel(key("b")),
                Event::CancelProject("p".into()),
                Event::BootRecovery {
                    generation: Generation(1),
                    live: None,
                    bypass_gate: true,
                    owed: 0
                },
                Event::BootRecovery {
                    generation: Generation(2),
                    live: None,
                    bypass_gate: false,
                    owed: 7
                },
                Event::Shutdown,
            ]
        );
    }

    #[test]
    fn recording_handle_hands_back_what_it_is_sent() {
        let (h, rx) = recording_handle();
        h.death(death_of(4), Generation(5));
        h.observe(&[super::super::machine::Observation {
            key: key("a"),
            busy: true,
        }]);
        assert_eq!(
            rx.try_iter().collect::<Vec<_>>(),
            vec![
                Event::Death {
                    ev: death_of(4),
                    generation: Generation(5)
                },
                Event::Observed(vec![super::super::machine::Observation {
                    key: key("a"),
                    busy: true,
                }]),
            ]
        );
    }

    /// Records the name of the thread each resume ran on.
    struct NamingRunner(Arc<Mutex<Vec<String>>>);

    impl ResumeRunner for NamingRunner {
        fn resume(&self, _: &SessionKey, _: Generation, _: ResumeMode) -> Option<ResumeReport> {
            let name = std::thread::current().name().unwrap_or("").to_string();
            self.0.lock().unwrap().push(name);
            Some(ResumeReport {
                outcome: ResumeOutcomeKind::Resumed,
                load_related: false,
            })
        }
    }

    /// A live server at boot that owes `a`, with ample memory.
    struct BootExec(Arc<NamingRunner>);

    impl Executor for BootExec {
        fn sample_headroom(&mut self) -> Option<HeadroomSnapshot> {
            Some(ample())
        }
        fn stop_resumes(&mut self) {}
        fn start_server(&mut self, _: bool, _: ServerStartHow) -> Result<ServerInstance, String> {
            Ok(inst(9))
        }
        fn reconcile(
            &mut self,
            _: Generation,
            _: ServerInstance,
        ) -> Result<ReconcileOutcome, String> {
            Ok(ReconcileOutcome::NewGeneration {
                to_resume: vec![key("a")],
            })
        }
        fn resume_runner(&self) -> Arc<dyn ResumeRunner> {
            Arc::clone(&self.0) as Arc<dyn ResumeRunner>
        }
        fn notify(&mut self, _: &str, _: &str) {}
        fn emit(&mut self, _: &RecoveryPayload) {}
    }

    /// Spawn a controller's driver (with `dispatch`, or the default), recover
    /// one session at boot through the handle, and name the threads its resume
    /// ran on, as seen through the view the controller returned.
    fn spawned_resume_threads(dispatch: Option<ResumeDispatch>) -> Vec<String> {
        let (handle, view, parked) = controller(RecoveryParams::default(), Box::new(NoopRecorder));
        let parked = match dispatch {
            Some(d) => parked.with_dispatch(d),
            None => parked,
        };
        let names = Arc::new(Mutex::new(Vec::new()));
        let runner = Arc::new(NamingRunner(Arc::clone(&names)));
        let join = parked.spawn(Box::new(BootExec(runner))).unwrap();
        handle.boot_recovery(Generation(1), Some(inst(5)), false, 0);
        let deadline = Instant::now() + Duration::from_secs(30);
        let settled = || {
            let v = view.read().unwrap();
            v.phase == Phase::Healthy && v.settled.contains(&key("a"))
        };
        while !settled() && Instant::now() < deadline {
            std::thread::yield_now();
        }
        assert!(settled(), "the view never showed `a` settled");
        assert_eq!(handle.snapshot().phase, Phase::Healthy);
        handle.shutdown();
        join.join().unwrap();
        let names = names.lock().unwrap().clone();
        names
    }

    #[test]
    fn a_spawned_driver_resumes_on_workers_unless_told_to_resume_inline() {
        assert_eq!(spawned_resume_threads(None), vec!["herdr-resume"]);
        assert_eq!(
            spawned_resume_threads(Some(ResumeDispatch::Threads)),
            vec!["herdr-resume"]
        );
        // Inline resumes run on the driver's own thread.
        assert_eq!(
            spawned_resume_threads(Some(ResumeDispatch::Inline)),
            vec!["herdr-recovery"]
        );
    }

    // -- resume workers and the drain

    const WAIT: Duration = Duration::from_secs(30);

    /// Wait until `threads` has a caller inside `wait_idle` (the driver drains).
    fn until_draining(threads: &ResumeThreads) {
        let deadline = Instant::now() + WAIT;
        while threads.waiting() == 0 {
            assert!(
                Instant::now() < deadline,
                "the driver never started draining"
            );
            std::thread::yield_now();
        }
    }

    fn starts(calls: &[Call]) -> usize {
        calls.iter().filter(|c| matches!(c, Call::Start(_))).count()
    }

    /// The calls from the first server start on, without emits or samples.
    fn from_start(calls: Vec<Call>) -> Vec<Call> {
        let calls: Vec<Call> = without_emits(calls)
            .into_iter()
            .filter(|c| *c != Call::Sample)
            .collect();
        let i = calls
            .iter()
            .position(|c| matches!(c, Call::Start(_)))
            .expect("a start");
        calls[i..].to_vec()
    }

    fn held_rig(to_resume: Vec<SessionKey>, params: RecoveryParams) -> Rig {
        let r = rig_params(
            to_resume,
            Vec::new(),
            false,
            ResumeDispatch::Threads,
            params,
        );
        *r.runner.behaviour.lock().unwrap() = Behaviour::Hold;
        r
    }

    fn death_of_boot_server() -> Event {
        Event::Death {
            ev: death_of(5),
            generation: Generation(2),
        }
    }

    #[test]
    fn resume_threads_count_a_running_resume_until_it_ends() {
        let mut r = held_rig(vec![key("a")], RecoveryParams::default());
        assert!(r.threads.wait_idle(Duration::ZERO), "idle at once");
        r.driver.feed(boot_live());
        assert_eq!(r.entered.recv_timeout(WAIT).unwrap(), key("a"));
        assert_eq!(r.threads.count(), 1);
        assert_eq!(r.threads.running_keys(), vec![key("a")]);
        // The handle the host holds sees the same set as the driver.
        assert!(
            !r.threads.wait_idle(Duration::from_millis(20)),
            "still held"
        );
        r.runner.gate.release();
        assert!(r.threads.wait_idle(WAIT));
        assert_eq!(r.threads.count(), 0);
        assert!(r.threads.running_keys().is_empty());
        assert_eq!(
            result_keys(&worker_results(&r, 1)),
            HashSet::from([key("a")])
        );
    }

    #[test]
    fn resume_threads_clear_whether_the_worker_sends_a_result_or_not() {
        for behaviour in [
            Behaviour::Resume,
            Behaviour::Fail,
            Behaviour::Skip,
            Behaviour::Panic,
        ] {
            let mut r = rig_with(
                vec![key("a"), key("b")],
                Vec::new(),
                false,
                ResumeDispatch::Threads,
            );
            *r.runner.behaviour.lock().unwrap() = behaviour;
            r.driver.feed(boot_live());
            assert!(r.threads.wait_idle(WAIT), "{behaviour:?}");
            assert_eq!(r.threads.count(), 0, "{behaviour:?}");
            let sent: Vec<Event> = r.rx.try_iter().collect();
            let want = if behaviour == Behaviour::Skip { 0 } else { 2 };
            assert_eq!(sent.len(), want, "{behaviour:?}: {sent:?}");
        }
    }

    #[test]
    fn a_worker_that_unwinds_still_leaves_the_set() {
        let threads = ResumeThreads::default();
        let mark = threads.enter(7, key("a"));
        assert_eq!(threads.count(), 1);
        let join = std::thread::spawn(move || {
            let _mark = mark;
            panic!("the worker died");
        });
        assert!(join.join().is_err());
        assert_eq!(threads.count(), 0);
        assert!(threads.wait_idle(Duration::ZERO));
        // Entries leave by attempt: the same key twice is two workers.
        let one = threads.enter(1, key("a"));
        let two = threads.enter(2, key("a"));
        drop(one);
        assert_eq!(threads.running_keys(), vec![key("a")]);
        drop(two);
        assert_eq!(threads.count(), 0);
    }

    #[test]
    fn a_death_during_a_run_waits_for_the_old_worker_before_restarting() {
        let mut r = held_rig(vec![key("a")], RecoveryParams::default());
        r.driver.feed(boot_live());
        assert_eq!(r.entered.recv_timeout(WAIT).unwrap(), key("a"));
        let threads = r.threads.clone();
        let calls = Arc::clone(&r.calls);
        let runner = Arc::clone(&r.runner);
        let join = std::thread::spawn(move || {
            r.driver.feed(death_of_boot_server());
            r.settle();
            r
        });
        until_draining(&threads);
        assert_eq!(
            starts(&calls.lock().unwrap()),
            0,
            "started over a live worker"
        );
        runner.gate.release();
        let r = join.join().unwrap();
        assert_eq!(
            from_start(r.calls())[..2],
            [Call::Start(false), Call::Reconcile(Generation(2))]
        );
        assert_eq!(r.phase(), Phase::Resuming, "the new run resumes `a`");
        assert!(r.threads.wait_idle(WAIT));
    }

    /// A user restart accepted while a resume is still on its thread (recovery
    /// paused with it in flight): the driver has the executor stop the resumes
    /// before it waits for them, so the wait ends as soon as the resume reaches
    /// its next step, not at the drain bound, and the start follows at once.
    #[test]
    fn a_user_restart_stops_running_resumes_before_it_waits_for_them() {
        let mut r = held_rig(vec![key("a")], RecoveryParams::default());
        r.driver = r.driver.with_drain_bound(WAIT);
        r.stop_releases.store(true, Ordering::SeqCst);
        r.driver.feed(boot_live());
        assert_eq!(r.entered.recv_timeout(WAIT).unwrap(), key("a"));
        r.driver.feed(Event::DriverFault);
        assert_eq!(r.phase(), Phase::Paused);
        assert_eq!(r.threads.count(), 1, "still on its thread");
        assert_eq!(r.resume_stops.load(Ordering::SeqCst), 0);
        let started = Instant::now();
        r.driver.feed(Event::UserRestart {
            generation: Generation(3),
        });
        let took = started.elapsed();
        assert_eq!(r.resume_stops.load(Ordering::SeqCst), 1);
        assert!(took < WAIT / 3, "waited out the drain: {took:?}");
        assert_eq!(starts(&r.calls()), 1);
        assert!(r.threads.wait_idle(WAIT));
    }

    #[test]
    fn past_the_drain_bound_the_driver_goes_ahead() {
        let mut r = held_rig(vec![key("a")], RecoveryParams::default());
        r.driver = r.driver.with_drain_bound(Duration::from_millis(20));
        r.driver.feed(boot_live());
        assert_eq!(r.entered.recv_timeout(WAIT).unwrap(), key("a"));
        r.driver.feed(death_of_boot_server());
        r.settle();
        // Started and reconciled with the old worker still running; the new
        // run's resume of `a` is held too.
        assert_eq!(
            from_start(r.calls())[..2],
            [Call::Start(false), Call::Reconcile(Generation(2))]
        );
        assert_eq!(r.threads.running_keys(), vec![key("a"), key("a")]);
        r.runner.gate.release();
        assert!(r.threads.wait_idle(WAIT));
    }

    #[test]
    fn a_shutdown_sent_during_the_drain_is_read_after_it() {
        // No sustained memory wait, so the death goes straight to a start.
        let params = RecoveryParams {
            sustain: Duration::ZERO,
            ..RecoveryParams::default()
        };
        let Rig {
            driver,
            rx,
            threads,
            calls,
            runner,
            entered,
            ..
        } = held_rig(vec![key("a")], params);
        let tx = driver.tx.clone();
        let join = std::thread::spawn(move || driver.run(rx));
        tx.send(boot_live()).unwrap();
        assert_eq!(entered.recv_timeout(WAIT).unwrap(), key("a"));
        tx.send(death_of_boot_server()).unwrap();
        until_draining(&threads);
        tx.send(Event::Shutdown).unwrap();
        assert_eq!(starts(&calls.lock().unwrap()), 0);
        runner.gate.release();
        join.join().unwrap();
        // The death the drain held up still ran to its start and reconcile
        // before the shutdown ended the driver.
        let calls = calls.lock().unwrap().clone();
        assert_eq!(
            from_start(calls)[..2],
            [Call::Start(false), Call::Reconcile(Generation(2))]
        );
        assert!(threads.wait_idle(WAIT));
    }

    #[test]
    fn the_gate_view_publishes_the_queued_keys() {
        let params = RecoveryParams {
            resume_concurrency: 1,
            ..RecoveryParams::default()
        };
        let mut r = held_rig(vec![key("a"), key("b")], params);
        r.driver.feed(boot_live());
        {
            let view = r.view.read().unwrap();
            assert_eq!(view.phase, Phase::Resuming);
            assert_eq!(view.inflight, HashSet::from([key("a")]));
            assert_eq!(view.queued, HashSet::from([key("b")]));
        }
        r.runner.gate.release();
        let results = worker_results(&r, 1);
        r.driver.feed(results.into_iter().next().unwrap());
        {
            let view = r.view.read().unwrap();
            assert_eq!(view.inflight, HashSet::from([key("b")]));
            assert!(view.queued.is_empty());
        }
        // The person launched `b` while it resumes: it stays in flight.
        r.driver.feed(Event::UserTook(key("b")));
        assert_eq!(r.view.read().unwrap().inflight, HashSet::from([key("b")]));
        assert!(r.threads.wait_idle(WAIT));
    }

    /// A crash episode resuming `a`, recording its gauges into `gauges`.
    fn episode_into(gauges: &Arc<Registry>, params: RecoveryParams) {
        let mut r = rig_params(
            vec![key("a")],
            vec![Some(low()), Some(ample())],
            false,
            ResumeDispatch::Inline,
            params,
        );
        r.driver = r.driver.with_gauges(Arc::clone(gauges));
        r.observe(&[key("a")]);
        r.driver.feed(Event::Death {
            ev: death_of(1),
            generation: Generation(2),
        });
        r.settle();
        assert_eq!(r.phase(), Phase::Healthy);
    }

    #[test]
    fn record_timing_sets_the_final_cap_gauge_to_the_largest_seen() {
        let gauges = Arc::new(Registry::new());
        assert_eq!(gauges.gauge(Gauge::RecoveryFinalCap), 0);
        let three = RecoveryParams {
            resume_concurrency: 3,
            ..RecoveryParams::default()
        };
        episode_into(&gauges, three);
        assert_eq!(gauges.gauge(Gauge::RecoveryFinalCap), 3);
        // A later episode that finished at a lower cap keeps the largest.
        let serial = RecoveryParams {
            resume_concurrency: 1,
            ..RecoveryParams::default()
        };
        episode_into(&gauges, serial);
        assert_eq!(gauges.gauge(Gauge::RecoveryFinalCap), 3);
    }
}
