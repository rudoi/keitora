//! [`Exec`]: the one executor every live Surface runs on, and its event stream.

use std::sync::{mpsc, Arc};

use futures::channel::mpsc::unbounded;
use futures::future::{self, FutureExt};
use keitora_core::locks::lock;
use keitora_core::projects;
use keitora_surfaces::transfer::TransferOutcome;
use keitora_surfaces::{BackendError, BackendFuture, CliKind, Event, EventReceiver, Events};

use super::{
    failed, live_app_env, no_sessions, on_thread, quit_hook, recovery_settled, start_recovery,
    transcript_source, Home, State, Worker, SETTLE_CAP, SETTLE_POLL,
};
use crate::flows::drive as flow_drive;
use crate::flows::transfer::{self as flow_transfer, Mode};
use crate::flows::FlowParts;
use crate::health::{HealthMonitor, HealthParts};
use crate::hooks::{HookParts, HookWriter};
use crate::opener::Opener;
use crate::poll::{Poller, PERIOD as POLL_PERIOD};
use crate::sessions::hold::MoveHold;
use crate::sessions::moved::{MovedChoice, MovedWaiting};
use crate::sessions::recovery::{self as rec, Recovery};
use crate::sessions::{HostParts, SessionMap, SessionTuning, Sessions};
use crate::settings::{Settings, SettingsParts};
use crate::status::StatusLink;
/// The plumbing every live Surface shares: the home's state, the worker every read and
/// write runs on, the session poll, the settings services, the home's sessions and
/// their worker, the session hooks and the status link. The last Surface dropped
/// releases it all.
pub struct Exec {
    pub(crate) state: Arc<State>,
    pub(crate) worker: Worker,
    pub(crate) poller: Arc<Poller>,
    /// Dropping it (with the executor) ends the session poll.
    pub(crate) _stop_poll: mpsc::Sender<()>,
    #[cfg(test)]
    pub(crate) poll_thread: std::sync::Mutex<Option<std::thread::JoinHandle<()>>>,
    /// The settings drawer's dependency setup and agent update tracking, on their own
    /// worker.
    pub(crate) settings: Settings,
    /// The home's sessions and the worker their actions run on (never the rail's);
    /// `None` without a host, when every session action is refused.
    pub(crate) sessions: Option<(Arc<Sessions>, Worker)>,
    /// Keeps the shown project's session hooks in place; `None` when this home may write
    /// none (or a test left it out).
    pub(crate) hooks: Option<HookWriter>,
    /// The home's status file, released (rows and lease) when the executor goes; `None`
    /// on any other home (or when a test left it out).
    pub(crate) _status: Option<Arc<StatusLink>>,
}

impl Exec {
    /// Run a health evaluation now on the worker, outside its period. Blocks until done.
    #[cfg(test)]
    pub(crate) fn evaluate_health_now(&self) {
        let poller = Arc::clone(&self.poller);
        let _ = futures::executor::block_on(self.job(move |s| {
            poller.evaluate_health(s);
            Ok(())
        }));
    }

    /// Whether the poll steps a drive turn tracker (and hands it to the health monitor).
    #[cfg(test)]
    pub(crate) fn tracks_turns(&self) -> bool {
        self.poller.tracks_turns()
    }

    /// The executor over its parts, with the session-hook writer when `hooks` is given and
    /// the health monitor when `health` is (both in production): every constructor's one body.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn build(
        home: Home,
        opener: Arc<dyn Opener>,
        parts: SettingsParts,
        host: Option<HostParts>,
        mut flows: FlowParts,
        hooks: Option<HookParts>,
        health: Option<HealthParts>,
        tuning: SessionTuning,
    ) -> Exec {
        let (worker, _thread) = Worker::spawn("keitora-real-backend");
        let status_target = (hooks.is_some() || health.is_some())
            .then(|| home.status_target())
            .flatten();
        let tools = home.tools.clone();
        let tools_env = home.host.spawn.string_pairs();
        // The home's shell lanes; a registry-only home has no session paths, so never a
        // host.
        let launcher = tuning.live_launcher.clone();
        let launch_hooks = crate::sessions::LaunchHooks {
            live: Arc::clone(&tuning.hook_live),
        };
        let sessions = match (home.sessions.clone(), host) {
            (Some(paths), Some(host)) => Some(Arc::new(
                Sessions::new(host, paths)
                    .with_launcher(launcher)
                    .with_hooks(launch_hooks)
                    .with_hold(tuning.hold)
                    .with_lost_claim_wait(tuning.lost_claim_wait),
            )),
            _ => None,
        };
        // One app env for the flows and the turn engine, resolved before the flows move, so
        // both honour the same `CODEX_HOME`.
        let app_env = flows
            .app_env
            .get_or_insert_with(|| live_app_env(&home.host.spawn))
            .clone();
        let state = State::with_sessions(home, opener, sessions.clone(), flows);
        // The update pane runs on the home's server too (a test's own pane stays).
        if let Some(se) = &sessions {
            let pane = crate::flows::agent_update::AgentUpdatePane::new(
                se.host(),
                se.io(),
                Arc::clone(&state.guard),
                crate::sessions::pane_env(se.paths()),
            );
            let _ = parts.pane.set(Arc::new(pane));
        }
        let sessions = sessions.map(|se| {
            let (session_worker, _thread) = Worker::spawn(rec::SESSION_WORKER);
            start_recovery(&se, &state, &session_worker, tuning);
            // A drive request's reset or wake relaunches on the session worker, like the
            // rail's launches, never on the serving thread.
            let (run_se, tx, weak) = (
                Arc::clone(&se),
                session_worker.tx.clone(),
                Arc::downgrade(&state),
            );
            state.drive_rt.set_runner(Box::new(move |job| {
                let (se, weak) = (Arc::clone(&run_se), weak.clone());
                tx.send(Box::new(move || {
                    if let Some(s) = weak.upgrade() {
                        crate::flows::drive_serve::run_job(&se, &s, job);
                    }
                }))
                .is_ok()
            }));
            let (boot, st) = (Arc::clone(&se), Arc::clone(&state));
            session_worker.queue(Box::new(move || {
                if let Err(e) = boot.boot(&st) {
                    eprintln!("keitora-app: the home's herdr server didn't start: {e:?}");
                }
            }));
            (se, session_worker)
        });
        let settings = Settings::new(
            state.view.clone(),
            tools,
            tools_env,
            Arc::downgrade(&state),
            Arc::clone(&state.guard),
            parts,
        );
        let poller = Poller::new();
        // The home's status file, published from the poll's ticks (the baseline's first),
        // with the turns its engine records.
        let tracks_turns = status_target.is_some();
        let status = status_target.map(|t| Arc::new(StatusLink::start(t)));
        if status.is_some() {
            keitora_probe_counters::stamps::stamp("status_link_started");
        }
        if let Some(link) = &status {
            // Its own lease is no other app: serving goes on under it.
            state.home().set_status_owner(link.instance_id());
            poller.publish_status(Arc::downgrade(link));
            if tracks_turns {
                let engine = transcript_source(state.home(), &state, &app_env).map_or_else(
                    crate::flows::turns::TurnEngine::new,
                    crate::flows::turns::TurnEngine::with_transcripts,
                );
                poller.track_turns(Arc::new(engine));
            }
        }
        // The health monitor, on every home. Its findings go to the status file with the
        // presence.
        if let Some(parts) = health {
            let sink = status
                .as_ref()
                .map(|l| Arc::clone(l) as Arc<dyn keitora_core::health::FindingSink>);
            poller.watch_health(HealthMonitor::new(parts, sink));
        }
        // The baseline goes first on the worker, ahead of the rail's first read.
        let (baseline, first) = (Arc::clone(&poller), Arc::clone(&state));
        worker.queue(Box::new(move || baseline.run_once(&first)));
        let queue = worker.tx.clone();
        // After each tick, the agents the user quit are looked for on the session worker.
        let after_tick = sessions.as_ref().map(|(se, session_worker)| {
            let tx = session_worker.tx.clone();
            quit_hook(Arc::downgrade(se), Arc::downgrade(&state), move |job| {
                tx.send(job).is_ok()
            })
        });
        // Never joined: the timer ends by itself once `_stop_poll` goes.
        let (stop, _poll_thread) = poller.spawn(
            Arc::downgrade(&state),
            move |job| queue.send(job).is_ok(),
            POLL_PERIOD,
            after_tick,
        );
        let hooks = hooks.and_then(|parts| HookWriter::spawn(state.view.clone(), parts));
        Exec {
            hooks,
            _status: status,
            state,
            worker,
            poller,
            _stop_poll: stop,
            #[cfg(test)]
            poll_thread: std::sync::Mutex::new(Some(_poll_thread)),
            settings,
            sessions,
        }
    }

    /// The running sessions' panes; `None` without a host.
    pub fn session_map(&self) -> Option<SessionMap> {
        self.sessions.as_ref().map(|(se, _)| se.map())
    }

    /// The terminal source over the sessions' panes, streamed through `port` (the host
    /// server's), its waits on `timer`; `None` without a host.
    pub fn pane_source(
        &self,
        port: Arc<dyn keitora_term::stream::StreamPort>,
        timer: Arc<dyn keitora_surfaces::Timer>,
    ) -> Option<Arc<keitora_surfaces::PaneSource>> {
        let map = self.session_map()?;
        Some(Arc::new(keitora_surfaces::PaneSource::new(
            Arc::new(map),
            port,
            timer,
        )))
    }

    /// Resolves once every session action queued so far (the server's start first) has
    /// run and recovery has settled what it started (its boot resumes, or a wait for
    /// memory or the user): it has published at least once and reads healthy, waiting
    /// for memory, or paused. Gives up (resolving) after [`SETTLE_CAP`]. At once without a
    /// host.
    pub fn wait_for_sessions(&self) -> BackendFuture<()> {
        let Some((se, _)) = &self.sessions else {
            return future::ready(Ok(())).boxed();
        };
        let queued = self.session_job(|_, _| Ok(()));
        let se = Arc::downgrade(se);
        async move {
            queued.await?;
            on_thread(move || {
                let deadline = std::time::Instant::now() + SETTLE_CAP;
                while std::time::Instant::now() < deadline {
                    let Some(se) = se.upgrade() else { break };
                    if recovery_settled(&se) {
                        break;
                    }
                    drop(se);
                    std::thread::sleep(SETTLE_POLL);
                }
                Ok(())
            })
            .await
        }
        .boxed()
    }

    /// The home's recovery link; `None` without a host, and while the sessions are held.
    pub(crate) fn recovery_unheld(&self) -> Option<&Recovery> {
        let (se, _) = self.sessions.as_ref()?;
        se.recovery().filter(|_| !se.held())
    }

    /// End recovery with the backend: the generation moves on first, so a resume still on
    /// its thread stops at its next step, then the driver is told to stop, then the resume
    /// threads are waited for (at most [`SHUTDOWN_RESUME_WAIT`]). Whether none still runs.
    pub(crate) fn close_recovery(&self) -> bool {
        let Some((se, _)) = &self.sessions else {
            return true;
        };
        se.bump_generation();
        let Some(r) = se.recovery() else {
            return true;
        };
        r.close();
        r.handle.resume_threads().wait_idle(SHUTDOWN_RESUME_WAIT)
    }

    /// Refuses while the sessions are held.
    pub(crate) fn refuse_held(&self) -> Result<(), BackendError> {
        match &self.sessions {
            Some((se, _)) => se.refuse_held(),
            None => Ok(()),
        }
    }

    /// The gate on a user launch or restart: admitted while recovery is healthy or resuming,
    /// refused while it restarts the server, waits for memory or is paused.
    pub(crate) fn admit_user(&self) -> Result<(), BackendError> {
        match &self.sessions {
            Some((se, _)) => {
                se.refuse_held()?;
                rec::admit_user(&se.gate_view())
            }
            None => Ok(()),
        }
    }

    /// Run `f` on the session worker; refused, with no host call, without a host.
    pub(crate) fn session_job<T: Send + 'static>(
        &self,
        f: impl FnOnce(&Arc<Sessions>, &Arc<State>) -> Result<T, BackendError> + Send + 'static,
    ) -> BackendFuture<T> {
        let Some((se, worker)) = &self.sessions else {
            return no_sessions(&self.state);
        };
        let (se, state) = (Arc::clone(se), Arc::clone(&self.state));
        worker.run(move || f(&se, &state))
    }

    /// Holds the sessions of a backend opened held ([`super::Live::open_held`]) until dropped;
    /// `None` without a host.
    pub fn move_hold(&self) -> Option<MoveHold> {
        let (se, worker) = self.sessions.as_ref()?;
        Some(MoveHold::new(se, &self.state, worker.sender()))
    }

    /// The sessions brought over from the old app that didn't reopen and wait for the
    /// person's choice; none without a host.
    pub fn moved_waiting(&self) -> BackendFuture<Vec<MovedWaiting>> {
        if self.sessions.is_none() {
            return future::ready(Ok(Vec::new())).boxed();
        }
        self.session_job(|se, s| Ok(se.moved_waiting(s)))
    }

    /// The person's `choice` for such a session of the project resolved as `project`; its
    /// generation. Admitted while recovery is healthy or resuming (a resume of the same lane
    /// holds it, and the choice is then refused), refused while it restarts the server,
    /// waits for memory or is paused.
    pub fn moved_choose(
        &self,
        project: &str,
        worktree: &str,
        choice: MovedChoice,
    ) -> BackendFuture<u64> {
        if let Err(e) = self.admit_user() {
            return future::ready(Err(e)).boxed();
        }
        let (p, w) = (project.to_string(), worktree.to_string());
        self.session_job(move |se, s| se.moved_choose(s, &p, &w, choice))
    }

    /// Read every project's session revision now on the worker, as the poll does on its
    /// period, and send `SessionsChanged` if one moved since the last read. For tests and
    /// tools that can't wait for the period. Blocks until the read is done.
    pub fn poll_sessions_once(&self) {
        let poller = Arc::clone(&self.poller);
        let _ = futures::executor::block_on(self.job(move |s| {
            poller.run_once(s);
            Ok(())
        }));
    }

    /// Wait until the backend's own background reads of the task DBs are done: a poll pass,
    /// queued behind any pass already on the worker, then the drive serve those passes
    /// start. Windows refuses to delete a file one of them still has open (only Windows'
    /// tests delete one).
    #[cfg(all(test, any(windows, target_os = "macos")))]
    pub(crate) fn settle_background_reads(&self) {
        self.poll_sessions_once();
        let until = std::time::Instant::now() + std::time::Duration::from_secs(10);
        while self.state().serving() {
            assert!(
                std::time::Instant::now() < until,
                "the drive serve never ended"
            );
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
    }

    /// The home's sessions, for tests that set their launch policy.
    #[cfg(test)]
    pub(crate) fn sessions_for_test(&self) -> Option<&Arc<Sessions>> {
        self.sessions.as_ref().map(|(se, _)| se)
    }

    /// The backend's state, for tests that drive its parts directly.
    #[cfg(test)]
    pub(crate) fn state(&self) -> &Arc<State> {
        &self.state
    }

    /// The session poll's timer thread, once (to watch it end with the backend).
    #[cfg(test)]
    pub(crate) fn take_poll_thread(&self) -> Option<std::thread::JoinHandle<()>> {
        lock(&self.poll_thread).take()
    }

    /// Stop the session poll's timer, leaving the poller reading: no tick is queued from
    /// then on, but [`Exec::poll_sessions_once`] and the health monitor still run.
    #[cfg(all(test, any(windows, target_os = "macos")))]
    pub(crate) fn stop_poll_timer(&self) {
        let _ = self._stop_poll.send(());
        if let Some(poll) = self.take_poll_thread() {
            let _ = poll.join();
        }
    }

    /// Stop the session poll and wait for the workers (the backend's, the drive serve's, the
    /// settings' and the sessions') to finish what is queued: no tick reads anything after this (one the timer queues late, its handle taken by a test,
    /// finds the poller quiet). A test's home is deleted only once its backend is quiet (and
    /// the backend's drop quiets it too), or a late tick could read a project whose files
    /// are half gone; a project missing its `keitora.toml` defaults its task DB into the
    /// user's home, which the live-path guard refuses by aborting the whole test binary.
    #[cfg(test)]
    pub(crate) fn quiesce(&self) {
        // The poll stops once; the workers and runs are waited for on every call, so work
        // started after an earlier quiesce is still waited for.
        if !self.poller.quiet() {
            let _ = self._stop_poll.send(());
            if let Some(poll) = self.take_poll_thread() {
                let _ = poll.join();
            }
        }
        let _ = futures::executor::block_on(self.job(|_| Ok(())));
        // No compute is still enqueuing now; wait out the discovery walks they queued.
        self.state.drain_activity_discovery();
        // A drive request serve a tick queued reads project configs too.
        self.state.wait_for_serves();
        let _ = futures::executor::block_on(self.wait_for_sessions());
        self.settings.quiesce();
    }

    /// How many session poll ticks panicked (none, unless something is wrong).
    pub fn session_poll_panics(&self) -> usize {
        self.poller.panics()
    }

    /// The home's registry file.
    #[cfg(test)]
    pub(crate) fn registry_path(&self) -> std::path::PathBuf {
        self.state.home.registry.clone()
    }

    /// Run the task write `f` on the worker, then read every DB's revisions at once, so the
    /// rail hears what the write changed (tasks, and a lane's current task) exactly once.
    pub(crate) fn write<T: Send + 'static>(
        &self,
        f: impl FnOnce(&State) -> Result<T, BackendError> + Send + 'static,
    ) -> BackendFuture<T> {
        let poller = Arc::clone(&self.poller);
        self.job(move |s| {
            let r = f(s);
            // Also after a failure: a write can commit its first step and fail a later one.
            poller.run_once(s);
            r
        })
    }

    /// Run `f` over the shared state on the worker.
    pub(crate) fn job<T: Send + 'static>(
        &self,
        f: impl FnOnce(&State) -> Result<T, BackendError> + Send + 'static,
    ) -> BackendFuture<T> {
        let state = Arc::clone(&self.state);
        self.worker.run(move || f(&state))
    }

    /// A transfer or switch: refused at once off the home's live lanes, else on its own
    /// thread.
    pub(crate) fn transfer_flow(
        &self,
        project: &str,
        worktree: &str,
        noun: &str,
        mode: impl FnOnce(keitora_tasks::CliKind) -> Mode,
        to: CliKind,
    ) -> BackendFuture<TransferOutcome> {
        // The one flow gate of this run: the thread runs as it answered.
        let checked = self
            .state
            .guard
            .require_flows(noun)
            .and_then(|_| crate::settings::tasks_cli(to));
        let to = match checked {
            Ok(to) => to,
            Err(e) => return future::ready(Err(e)).boxed(),
        };
        flow_transfer::spawn(&self.state, project, worktree, mode(to))
    }

    /// A drive action on the rail worker; the banner and the lanes are told once it
    /// wrote.
    pub(crate) fn drive_flow(
        &self,
        project: &str,
        driven: &str,
        action: flow_drive::Action,
    ) -> BackendFuture<u32> {
        let (project, driven) = (project.to_string(), driven.to_string());
        self.job(move |s| {
            let n = flow_drive::act(s, &project, &driven, action)?;
            s.send(Event::DrivesChanged { project });
            s.send(Event::SessionsChanged);
            Ok(n)
        })
    }

    pub(crate) fn open(&self, key: &str, worktree: &str, shell: bool) -> BackendFuture<()> {
        let (key, worktree) = (key.to_string(), worktree.to_string());
        self.job(move |s| {
            let user = s.load()?;
            State::require(&user, &key)?;
            let dir = projects::open::resolve_worktree_dir_in(&user, &key, &worktree)
                .map_err(BackendError::Invalid)?;
            let opened = if shell {
                s.opener.open_shell(&dir, &s.home.shell_env)
            } else {
                s.opener.open_path(&dir)
            };
            opened.map_err(failed)
        })
    }
}

impl Events for Exec {
    fn subscribe(&self) -> EventReceiver {
        let (tx, rx) = unbounded();
        lock(&self.state.subscribers).push(tx);
        rx
    }
}

/// How long the backend's close waits for resume threads to stop.
const SHUTDOWN_RESUME_WAIT: std::time::Duration = std::time::Duration::from_secs(3);

impl Drop for Exec {
    /// The perf sampler stops with the executor instead of running out its lease: now, and
    /// again after any subscription still queued on the worker.
    fn drop(&mut self) {
        // A transfer in flight stops at its next cancel check and persists nothing, and a
        // drive request serve stops before its next project or row.
        self.state.transfers.request_cancel_all();
        self.state.stop();
        self.state.perf.unsubscribe();
        let perf = Arc::clone(&self.state.perf);
        self.worker.queue(Box::new(move || perf.unsubscribe()));
        // Not while a test unwinds: a job stuck on a fake the test would have released
        // would hang it instead of reporting the failure.
        #[cfg(test)]
        if !std::thread::panicking() {
            self.quiesce();
        }
        // The recovery driver ends with the executor (its executor holds the session
        // worker's queue), and its resume threads before the backend's state goes.
        if !self.close_recovery() {
            log::warn!("herdr: resumes still running as the backend closes");
        }
    }
}
