//! Recovery of the home's own server: the shared recovery machine, run by the shared
//! driver over [`Sessions`].
//!
//! The driver runs on its own thread. Everything it does to the server and the sessions
//! ([`GpuiExecutor`], [`GpuiRunner`]) runs as a job on the session worker, so recovery's
//! host calls are serialized with the user's session actions; the driver waits for each
//! job's answer. No worker job ever waits on the driver: the session side only *sends* it
//! events (through the non-blocking [`RecoveryHandle`]). Resumes run one at a time
//! ([`ResumeDispatch::Inline`]), each on the driver thread through a worker job.
//!
//! The machine's inputs come from [`Sessions`] (boot, a death, a user restart, a
//! shutdown, a terminate), the backend (a project's removal, resume now, focus, start
//! fresh) and the transfer holds. A gate ([`admit_user`], [`admit_session`]) over the view
//! the driver publishes keeps user launches, restarts and pane closes from racing it.

use std::panic::{catch_unwind, AssertUnwindSafe};
use std::sync::mpsc;
use std::sync::{Arc, Mutex, RwLock, Weak};

use keitora_core::headroom::{Headroom, HeadroomSnapshot, SystemHeadroom};
use keitora_core::locks::lock;
use keitora_core::recovery::driver::{
    Executor, GateView, RecoveryHandle, ResumeReport, ResumeRunner,
};
use keitora_core::recovery::machine::{Phase, RecoveryParams, ResumeMode};
use keitora_core::recovery::payload::RecoveryPayload;
use keitora_core::server::{Generation, ReconcileOutcome, ServerInstance, ServerStartHow};
use keitora_core::session::SessionKey;
use keitora_surfaces::{BackendError, Event};
use keitora_surfaces::{
    DaemonRecovery, RecoveryItemState, RecoveryPhase, RecoveryQueueItem, RecoverySessionRef,
};

use super::launcher::{LiveAgentLauncher, Unlaunchable};
use super::HookLive;
use super::Sessions;
use crate::real::{Job, State};

/// The session worker's thread name: recovery never waits on it from there.
pub(crate) const SESSION_WORKER: &str = "keitora-real-sessions";

/// The refusal of a user action while recovery runs.
pub(crate) const RECOVERING: &str = "the session server is recovering";
/// The refusal of a user action while recovery is paused.
pub(crate) const PAUSED: &str = "the session server's recovery is paused";

/// How a backend's recovery is tuned: its parameters, where it reads memory headroom, and
/// who launches agents on live lanes. The default reads the parameters from the registry's
/// `[pty.herdr.recovery]`, samples the system's headroom, and launches nothing on live
/// lanes (the production sources).
#[derive(Clone)]
pub struct SessionTuning {
    /// `None`: from the home's registry (the defaults when it can't be read).
    pub recovery: Option<RecoveryParams>,
    /// The system's own by default.
    pub headroom: Arc<dyn Headroom>,
    /// The production launcher by default, which can't launch an agent on a live lane.
    pub live_launcher: Arc<dyn LiveAgentLauncher>,
    /// Where a live launch's hook fill finds the live binaries and the global Antigravity
    /// files, looked up per launch: the real ones by default (a test gives its own).
    pub(crate) hook_live: HookLive,
    /// Whether the sessions start held ([`super::hold`]); not by default.
    pub(crate) hold: bool,
}

/// A test's tuning: the production sources, the hook fill looking on the test's own host.
#[cfg(any(test, feature = "test-support"))]
impl Default for SessionTuning {
    fn default() -> Self {
        SessionTuning::for_host(&crate::real::HostEnv::for_tests())
    }
}

impl SessionTuning {
    /// The defaults, a live launch's hook fill looking on the machine `host` describes.
    pub(crate) fn for_host(host: &crate::real::HostEnv) -> SessionTuning {
        SessionTuning {
            recovery: None,
            headroom: Arc::new(SystemHeadroom),
            live_launcher: Arc::new(Unlaunchable),
            hook_live: crate::hooks::LivePaths::lookup(host),
            hold: false,
        }
    }
}

/// A backend's recovery link: the handle that feeds the driver, the gate view it
/// publishes and the last snapshot it emitted.
pub(crate) struct Recovery {
    pub(crate) handle: RecoveryHandle,
    view: Arc<RwLock<GateView>>,
    /// As the driver emitted it.
    snapshot: Mutex<DaemonRecovery>,
}

impl Recovery {
    pub(crate) fn new(handle: RecoveryHandle, view: Arc<RwLock<GateView>>) -> Recovery {
        Recovery {
            handle,
            view,
            snapshot: Mutex::new(DaemonRecovery::healthy()),
        }
    }

    /// The gate view the driver last published.
    pub(crate) fn view(&self) -> GateView {
        self.view
            .read()
            .map(|v| v.clone())
            .unwrap_or_else(|_| GateView {
                // A poisoned view admits nothing.
                phase: Phase::Paused,
                ..GateView::default()
            })
    }

    /// The phase of the gate view the driver last published ([`Recovery::view`]'s), without
    /// copying the view.
    pub(crate) fn phase(&self) -> Phase {
        // A poisoned view admits nothing.
        self.view.read().map_or(Phase::Paused, |v| v.phase)
    }

    /// The `seq` of the snapshot the driver last emitted ([`Recovery::snapshot`]'s), without
    /// copying the snapshot.
    pub(crate) fn seq(&self) -> u64 {
        lock(&self.snapshot).seq
    }

    /// The snapshot the driver last emitted (healthy before the first).
    pub(crate) fn snapshot(&self) -> DaemonRecovery {
        lock(&self.snapshot).clone()
    }

    /// Keep `snap` as the driver emitted it, and answer it as published (what
    /// [`Recovery::snapshot`] now reads).
    fn store(&self, snap: DaemonRecovery) -> DaemonRecovery {
        *lock(&self.snapshot) = snap.clone();
        snap
    }
}

// ── The gate ─────────────────────────────────────────────────────────────────

fn refusal(phase: Phase) -> BackendError {
    match phase {
        Phase::Paused => BackendError::Unavailable(PAUSED.into()),
        _ => BackendError::Unavailable(RECOVERING.into()),
    }
}

/// A user launch or restart: admitted only while recovery is healthy.
pub(crate) fn admit_user(view: &GateView) -> Result<(), BackendError> {
    match view.phase {
        Phase::Healthy => Ok(()),
        phase => Err(refusal(phase)),
    }
}

/// An action on a live session (closing its pane): admitted while healthy, and, unless
/// recovery is paused, for a session already resumed this episode or (while resuming)
/// the one being resumed.
pub(crate) fn admit_session(view: &GateView, key: &SessionKey) -> Result<(), BackendError> {
    match view.phase {
        Phase::Healthy => Ok(()),
        Phase::Paused => Err(refusal(Phase::Paused)),
        _ if view.settled.contains(key) => Ok(()),
        Phase::Resuming if view.inflight.contains(key) => Ok(()),
        phase => Err(refusal(phase)),
    }
}

// ── The payload ──────────────────────────────────────────────────────────────

fn model_phase(p: Phase) -> RecoveryPhase {
    match p {
        Phase::Healthy => RecoveryPhase::Healthy,
        Phase::Down => RecoveryPhase::Down,
        Phase::AwaitHeadroom => RecoveryPhase::AwaitHeadroom,
        Phase::Restarting => RecoveryPhase::Restarting,
        Phase::Reconciling => RecoveryPhase::Reconciling,
        Phase::Resuming => RecoveryPhase::Resuming,
        Phase::Paused => RecoveryPhase::Paused,
    }
}

fn item_state(s: &str) -> RecoveryItemState {
    match s {
        "resuming" => RecoveryItemState::Resuming,
        "suspended" => RecoveryItemState::Suspended,
        _ => RecoveryItemState::Queued,
    }
}

/// The model's recovery snapshot of the machine's payload.
pub fn map_payload(p: &RecoveryPayload) -> DaemonRecovery {
    DaemonRecovery {
        phase: model_phase(p.phase),
        reason: p.reason.clone(),
        reason_code: p.reason_code.map(str::to_string),
        queue: p
            .queue
            .iter()
            .map(|q| RecoveryQueueItem {
                project: q.project.clone(),
                worktree: q.worktree.clone(),
                state: item_state(q.state),
            })
            .collect(),
        settled: p
            .settled
            .iter()
            .map(|r| RecoverySessionRef {
                project: r.project.clone(),
                worktree: r.worktree.clone(),
            })
            .collect(),
        resumed: p.resumed,
        failed: p.failed,
        total: p.total,
        generation: p.generation,
        can_resume_now: p.can_resume_now,
        seq: p.seq,
    }
}

// ── The executor and the runner ──────────────────────────────────────────────

/// Runs recovery's work on the session worker and waits for its answer.
#[derive(Clone)]
pub(crate) struct WorkerLink {
    pub(crate) sessions: Weak<Sessions>,
    pub(crate) state: Weak<State>,
    pub(crate) worker: mpsc::Sender<Job>,
}

impl WorkerLink {
    /// Run `f` as a job on the session worker and wait for its answer. `None` when the
    /// worker has stopped, the backend is gone, or `f` panicked. Never called from the
    /// session worker itself (the job would wait behind its own caller).
    pub(crate) fn on_worker<T: Send + 'static>(
        &self,
        f: impl FnOnce(&Arc<Sessions>, &Arc<State>) -> T + Send + 'static,
    ) -> Option<T> {
        debug_assert_ne!(
            std::thread::current().name(),
            Some(SESSION_WORKER),
            "recovery waited on the session worker from the worker itself"
        );
        let (tx, rx) = mpsc::sync_channel(1);
        let (se, st) = (self.sessions.clone(), self.state.clone());
        let job: Job = Box::new(move || {
            let (Some(se), Some(st)) = (se.upgrade(), st.upgrade()) else {
                return;
            };
            match catch_unwind(AssertUnwindSafe(|| f(&se, &st))) {
                Ok(r) => {
                    let _ = tx.send(r);
                }
                Err(_) => eprintln!("keitora-app: a recovery job on the session worker hit a bug"),
            }
        });
        self.worker.send(job).ok()?;
        rx.recv().ok()
    }
}

/// Why a recovery step got no answer from the session worker.
const NO_WORKER: &str = "the backend has stopped";

/// What the recovery driver does to the home's server, through the session worker.
pub(crate) struct GpuiExecutor {
    pub(crate) link: WorkerLink,
    pub(crate) headroom: Arc<dyn Headroom>,
}

impl GpuiExecutor {
    pub(crate) fn new(link: WorkerLink, headroom: Arc<dyn Headroom>) -> GpuiExecutor {
        GpuiExecutor { link, headroom }
    }
}

impl Executor for GpuiExecutor {
    fn sample_headroom(&mut self) -> Option<HeadroomSnapshot> {
        self.headroom.sample()
    }

    fn start_server(
        &mut self,
        stop_first: bool,
        _how: ServerStartHow,
    ) -> Result<ServerInstance, String> {
        self.link
            .on_worker(move |se, s| se.recovery_start(s, stop_first))
            .unwrap_or_else(|| Err(NO_WORKER.into()))
    }

    fn reconcile(
        &mut self,
        generation: Generation,
        _observed: ServerInstance,
    ) -> Result<ReconcileOutcome, String> {
        // A server this start adopted still runs the panes an earlier run recorded: those
        // are taken back as they were. Every other owed session is resumed anew, through the
        // launcher, under recovery's generation.
        self.link
            .on_worker(move |se, s| se.reconcile(s, generation))
            .ok_or_else(|| NO_WORKER.into())
    }

    fn resume_runner(&self) -> Arc<dyn ResumeRunner> {
        Arc::new(GpuiRunner {
            link: self.link.clone(),
        })
    }

    /// No notification path here: the banner carries what a notification would.
    fn notify(&mut self, _title: &str, _body: &str) {}

    fn emit(&mut self, payload: &RecoveryPayload) {
        let mut snap = map_payload(payload);
        if let Some(se) = self.link.sessions.upgrade() {
            if let Some(r) = se.recovery() {
                snap = r.store(snap);
            }
        }
        if let Some(st) = self.link.state.upgrade() {
            st.send(Event::DaemonRecovery(snap));
        }
    }
}

/// Resumes one session on the session worker ([`Sessions::resume_one`]).
pub(crate) struct GpuiRunner {
    pub(crate) link: WorkerLink,
}

impl ResumeRunner for GpuiRunner {
    fn resume(
        &self,
        key: &SessionKey,
        generation: Generation,
        mode: ResumeMode,
    ) -> Option<ResumeReport> {
        let key = key.clone();
        self.link
            .on_worker(move |se, s| se.resume_one(s, &key, generation, mode))
            .unwrap_or_else(|| {
                Some(ResumeReport {
                    outcome: keitora_core::recovery::machine::ResumeOutcomeKind::Failed(
                        NO_WORKER.into(),
                    ),
                    load_related: false,
                })
            })
    }
}

#[cfg(test)]
mod tests {
    use std::collections::HashSet;

    use keitora_core::recovery::payload::{QueueItem, SessionRef};

    use super::*;

    fn key(w: &str) -> SessionKey {
        SessionKey {
            project: "proj-core".into(),
            worktree: w.into(),
        }
    }

    fn view(phase: Phase, inflight: &[&str], settled: &[&str]) -> GateView {
        GateView {
            phase,
            inflight: inflight.iter().map(|w| key(w)).collect::<HashSet<_>>(),
            settled: settled.iter().map(|w| key(w)).collect::<HashSet<_>>(),
        }
    }

    const PHASES: [Phase; 7] = [
        Phase::Healthy,
        Phase::Down,
        Phase::AwaitHeadroom,
        Phase::Restarting,
        Phase::Reconciling,
        Phase::Resuming,
        Phase::Paused,
    ];

    fn text<T: std::fmt::Debug>(r: Result<T, BackendError>) -> Option<String> {
        r.err().map(|e| match e {
            BackendError::Unavailable(m) => m,
            other => panic!("not unavailable: {other:?}"),
        })
    }

    #[test]
    fn a_user_launch_is_admitted_only_while_healthy() {
        for phase in PHASES {
            // Neither a settled nor an in-flight key earns a user launch an exception.
            let v = view(phase, &["alpha"], &["alpha"]);
            let want = match phase {
                Phase::Healthy => None,
                Phase::Paused => Some(PAUSED.to_string()),
                _ => Some(RECOVERING.to_string()),
            };
            assert_eq!(text(admit_user(&v)), want, "{phase:?}");
        }
    }

    #[test]
    fn a_session_action_is_admitted_for_a_settled_or_in_flight_key_unless_paused() {
        for phase in PHASES {
            let v = view(phase, &["bravo"], &["alpha"]);
            let settled = text(admit_session(&v, &key("alpha")));
            let inflight = text(admit_session(&v, &key("bravo")));
            let other = text(admit_session(&v, &key("charlie")));
            match phase {
                Phase::Healthy => assert_eq!((settled, inflight, other), (None, None, None)),
                Phase::Paused => {
                    for t in [settled, inflight, other] {
                        assert_eq!(t.as_deref(), Some(PAUSED), "{phase:?}");
                    }
                }
                Phase::Resuming => {
                    assert_eq!((settled, inflight), (None, None));
                    assert_eq!(other.as_deref(), Some(RECOVERING));
                }
                _ => {
                    assert_eq!(settled, None, "{phase:?}");
                    assert_eq!(inflight.as_deref(), Some(RECOVERING), "{phase:?}");
                    assert_eq!(other.as_deref(), Some(RECOVERING), "{phase:?}");
                }
            }
        }
    }

    #[test]
    fn the_payload_maps_field_for_field_over_every_phase_and_item_state() {
        let model = [
            RecoveryPhase::Healthy,
            RecoveryPhase::Down,
            RecoveryPhase::AwaitHeadroom,
            RecoveryPhase::Restarting,
            RecoveryPhase::Reconciling,
            RecoveryPhase::Resuming,
            RecoveryPhase::Paused,
        ];
        for (i, (phase, want)) in PHASES.into_iter().zip(model).enumerate() {
            let n = i as u32;
            let p = RecoveryPayload {
                phase,
                reason: Some(format!("why {n}")),
                reason_code: (i % 2 == 0).then_some("headroom_cap"),
                queue: ["queued", "resuming", "suspended"]
                    .into_iter()
                    .map(|state| QueueItem {
                        project: "proj-core".into(),
                        worktree: state.into(),
                        state,
                    })
                    .collect(),
                settled: vec![SessionRef {
                    project: "proj-core".into(),
                    worktree: "alpha".into(),
                }],
                resumed: n,
                failed: n + 1,
                total: n + 2,
                generation: u64::from(n) + 3,
                can_resume_now: i % 2 == 1,
                seq: u64::from(n) + 4,
            };
            let got = map_payload(&p);
            let queue: Vec<(String, RecoveryItemState)> = got
                .queue
                .iter()
                .map(|q| (q.worktree.clone(), q.state))
                .collect();
            assert_eq!(
                queue,
                [
                    ("queued".to_string(), RecoveryItemState::Queued),
                    ("resuming".into(), RecoveryItemState::Resuming),
                    ("suspended".into(), RecoveryItemState::Suspended),
                ]
            );
            assert_eq!(
                got,
                DaemonRecovery {
                    phase: want,
                    reason: Some(format!("why {n}")),
                    reason_code: (i % 2 == 0).then(|| "headroom_cap".to_string()),
                    queue: got.queue.clone(),
                    settled: vec![RecoverySessionRef {
                        project: "proj-core".into(),
                        worktree: "alpha".into(),
                    }],
                    resumed: n,
                    failed: n + 1,
                    total: n + 2,
                    generation: u64::from(n) + 3,
                    can_resume_now: i % 2 == 1,
                    seq: u64::from(n) + 4,
                },
                "{phase:?}"
            );
        }
    }

    #[test]
    fn a_poisoned_view_admits_nothing() {
        let (handle, _rx) = keitora_core::recovery::driver::recording_handle();
        let v = Arc::new(RwLock::new(GateView::default()));
        let r = Recovery::new(handle, Arc::clone(&v));
        let poisoner = Arc::clone(&v);
        let _ = std::thread::spawn(move || {
            let _guard = poisoner.write().unwrap();
            panic!("poison the view");
        })
        .join();
        assert!(admit_user(&r.view()).is_err());
    }
}
