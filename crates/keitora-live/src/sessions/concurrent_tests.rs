//! Recovery resuming lanes on threads of their own, on the fake host: several resumes at
//! once, user launches admitted beside them (and recovery told it no longer owes those
//! lanes), the generation moved on as a new run starts and as the backend closes, the old
//! run's resume threads waited for, and the active project resumed first.

use std::collections::{HashMap, HashSet};
use std::sync::mpsc::{channel, Receiver};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use futures::executor::block_on;
use keitora_core::locks::lock;
use keitora_core::recovery::driver::ResumeDispatch;
use keitora_core::recovery::machine::RecoveryParams;
use keitora_surfaces::{RecoveryPhase, Sessions as _};

use super::fake::{self, FakeHost};
use super::tests::{
    backend, backend_tuned, claude_projects, flags, key_in, lane_folder, outcome, parts, phase,
    set_flags, test_home, LIVE, P, POLL, W, WAIT,
};
use super::*;
use crate::flows::fakes::Gate;
use crate::real::Live;
use crate::test_util::eventually;

/// How long a test waits for recovery to reach a phase or to settle.
const RECOVERY_WAIT: Duration = Duration::from_secs(30);

/// A lane: its resolved project, its registry key and its worktree.
type Lane = (&'static str, &'static str, &'static str);

const ALPHA: Lane = (P, "proj", W);
const PROJ: Lane = (P, "proj", "proj");
const OTHER: Lane = ("other-proj", "other-proj", "other-proj");
const TOOLS: Lane = ("shared-tools", "shared-tools", "shared-tools");
const BRAVO: Lane = ("shared-tools", "shared-tools", "bravo");

fn lane_key((project, _, wt): Lane) -> SessionKey {
    key_in(project, wt)
}

fn launch(b: &Live, (project, _, wt): Lane) -> u64 {
    block_on(b.session_launch(project, wt, false)).unwrap_or_else(|e| panic!("{wt}: {e:?}"))
}

fn dir(b: &Live, (_, key, wt): Lane) -> std::path::PathBuf {
    lane_folder(b, key, wt)
}

fn recovery(b: &Live) -> &recovery::Recovery {
    b.sessions_for_test().unwrap().recovery().unwrap()
}

/// A backend on a host that plays Claude (so a resume comes back in its conversation and is
/// watched), whose recovery resumes up to `cap` lanes at once, dispatched as `dispatch`.
fn tuned(
    sb: &keitora_test_home::TestHome,
    cap: u32,
    dispatch: ResumeDispatch,
) -> (Live, Arc<FakeHost>) {
    let host = Arc::new(FakeHost::with_claude_projects(claude_projects(sb)));
    let tuning = SessionTuning {
        recovery: Some(RecoveryParams {
            resume_concurrency: cap,
            ..fake::quick_recovery()
        }),
        dispatch,
        ..fake::quick_tuning(Arc::default())
    };
    (backend_tuned(sb, &host, tuning), host)
}

/// Hold every watched launch of a worktree in `wts` as its early-exit watch begins (its
/// pane bound, the lane still pending) until the gate opens; each one held is told on the
/// receiver.
fn hold_watches(se: &Sessions, wts: &'static [&'static str]) -> (Receiver<String>, Arc<Gate>) {
    let (tx, rx) = channel();
    let tx = Mutex::new(tx);
    let gate = Arc::new(Gate::default());
    let held = Arc::clone(&gate);
    *lock(&se.test_hooks.watch_start) = Some(Arc::new(move |wt: &str| {
        if wts.contains(&wt) {
            let _ = lock(&tx).send(wt.to_string());
            held.wait();
        }
    }));
    (rx, gate)
}

/// The most of `keys` whose resume ran at once, from the keyed resume stamps in `stamps`
/// (other keys, and other tests' stamps of other lanes, are left out).
fn max_overlap(stamps: &[(&'static str, Option<String>)], keys: &[SessionKey]) -> usize {
    let keys: HashSet<String> = keys.iter().map(ToString::to_string).collect();
    let mut running: HashMap<String, u32> = HashMap::new();
    let mut most = 0;
    for (name, key) in stamps {
        let Some(key) = key.as_ref().filter(|k| keys.contains(*k)) else {
            continue;
        };
        let n = running.entry(key.clone()).or_default();
        match *name {
            "resume_one_start" => *n += 1,
            "resume_one_done" => *n = n.saturating_sub(1),
            _ => continue,
        }
        most = most.max(running.values().filter(|n| **n > 0).count());
    }
    most
}

/// The lanes whose folder each create on `host` ran in, in order (lanes from `lanes`).
fn create_order(b: &Live, host: &FakeHost, lanes: &[Lane]) -> Vec<SessionKey> {
    let by_dir: Vec<(String, SessionKey)> = lanes
        .iter()
        .map(|l| (format!("create {}", dir(b, *l).display()), lane_key(*l)))
        .collect();
    host.calls()
        .iter()
        .filter_map(|c| by_dir.iter().find(|(d, _)| d == c).map(|(_, k)| k.clone()))
        .collect()
}

// ---- concurrency ---------------------------------------------------------------------

/// With a cap of three, three lanes held mid-watch are all resuming at once, and a user
/// launch of a fourth lane completes while they are held; recovery is told it took that
/// lane, which then counts as settled.
#[test]
fn three_resumes_run_at_once_and_a_user_launch_completes_beside_them() {
    use keitora_probe_counters::stamps::with_shared_recorder;
    let (_tmp, sb) = test_home();
    let (b, host) = tuned(&sb, 3, ResumeDispatch::Threads);
    let resumed = [ALPHA, OTHER, TOOLS];
    for lane in resumed {
        launch(&b, lane);
    }
    let se = Arc::clone(b.sessions_for_test().unwrap());
    let (held, gate) = hold_watches(&se, &[W, "other-proj", "shared-tools"]);
    let keys: Vec<SessionKey> = resumed.iter().map(|l| lane_key(*l)).collect();
    let ((), stamps) = with_shared_recorder(|| {
        host.crash("test crash");
        let mut got: Vec<String> = (0..3)
            .map(|_| {
                held.recv_timeout(RECOVERY_WAIT)
                    .expect("a resume held mid-watch")
            })
            .collect();
        got.sort();
        assert_eq!(got, ["alpha", "other-proj", "shared-tools"]);
        assert_eq!(phase(&b), RecoveryPhase::Resuming);
        assert_eq!(recovery(&b).handle.resume_threads().count(), 3);
        let view = se.gate_view();
        assert_eq!(view.inflight, keys.iter().cloned().collect::<HashSet<_>>());
        // A fourth lane, launched while the three are held.
        let gen = launch(&b, BRAVO);
        let map = b.session_map().unwrap();
        assert_eq!(map.get("shared-tools", "bravo").unwrap().gen, gen);
        assert_eq!(
            recovery(&b).handle.resume_threads().count(),
            3,
            "still held"
        );
        assert!(
            eventually(WAIT, POLL, || se
                .gate_view()
                .settled
                .contains(&lane_key(BRAVO))),
            "{:?}",
            se.gate_view()
        );
        gate.open();
        block_on(b.wait_for_sessions()).unwrap();
    });
    *lock(&se.test_hooks.watch_start) = None;
    assert_eq!(max_overlap(&stamps, &keys), 3, "{stamps:?}");
    assert_eq!(phase(&b), RecoveryPhase::Healthy);
    let map = b.session_map().unwrap();
    for (_, key, wt) in resumed {
        assert!(map.get(key, wt).is_some(), "{key}/{wt} resumed");
    }
}

/// A user launch of a lane recovery still has queued takes it from recovery: the lane leaves
/// the queue, counts as settled, and is never resumed; the run then ends healthy.
#[test]
fn a_user_launch_of_a_queued_lane_takes_it_from_recovery() {
    let (_tmp, sb) = test_home();
    let (b, host) = tuned(&sb, 1, ResumeDispatch::Threads);
    launch(&b, ALPHA);
    launch(&b, PROJ);
    let se = Arc::clone(b.sessions_for_test().unwrap());
    let holds: Vec<(Lane, std::path::PathBuf, std::sync::mpsc::Sender<()>)> = [ALPHA, PROJ]
        .into_iter()
        .map(|l| {
            let d = dir(&b, l);
            let tx = host.hold_create_in(&d);
            (l, d, tx)
        })
        .collect();
    host.crash("test crash");
    // One lane's resume holds the only slot inside its create; the other waits queued.
    assert!(eventually(RECOVERY_WAIT, POLL, || holds
        .iter()
        .any(|(_, d, _)| !host.create_hold_waits_in(d))));
    let (running, queued): (Vec<_>, Vec<_>) = holds
        .into_iter()
        .partition(|(_, d, _)| !host.create_hold_waits_in(d));
    let (run_lane, _, run_go) = running.into_iter().next().unwrap();
    let (user_lane, user_dir, user_go) = queued.into_iter().next().unwrap();
    assert!(se.gate_view().queued.contains(&lane_key(user_lane)));
    assert_eq!(recovery(&b).handle.snapshot().total, 2);
    // The person launches the queued lane (its create no longer held).
    user_go.send(()).unwrap();
    let gen = launch(&b, user_lane);
    assert!(
        eventually(WAIT, POLL, || {
            let v = se.gate_view();
            !v.queued.contains(&lane_key(user_lane)) && v.settled.contains(&lane_key(user_lane))
        }),
        "{:?}",
        se.gate_view()
    );
    assert_eq!(recovery(&b).handle.snapshot().total, 1);
    assert!(se.gate_view().inflight.contains(&lane_key(run_lane)));
    run_go.send(()).unwrap();
    block_on(b.wait_for_sessions()).unwrap();
    assert_eq!(phase(&b), RecoveryPhase::Healthy);
    let (_, key, wt) = user_lane;
    assert_eq!(b.session_map().unwrap().get(key, wt).unwrap().gen, gen);
    let creates = host
        .calls()
        .iter()
        .filter(|c| **c == format!("create {}", user_dir.display()))
        .count();
    assert_eq!(
        creates, 2,
        "its first launch and the person's: never resumed"
    );
}

/// A pane the person launched while recovery resumes is theirs to close at once: neither
/// queued nor settled, it is admitted.
#[test]
fn closing_a_pane_launched_while_resuming_is_admitted() {
    let (_tmp, sb) = test_home();
    let (b, host) = tuned(&sb, 1, ResumeDispatch::Threads);
    launch(&b, ALPHA);
    let d = dir(&b, ALPHA);
    let go = host.hold_create_in(&d);
    host.crash("test crash");
    assert!(eventually(RECOVERY_WAIT, POLL, || !host.create_hold_waits_in(&d)));
    assert_eq!(phase(&b), RecoveryPhase::Resuming);
    launch(&b, PROJ);
    let pane = b.session_map().unwrap().get("proj", "proj").unwrap().pane();
    block_on(b.session_terminate(P, "proj")).expect("its close admitted while resuming");
    assert!(b.session_map().unwrap().get_raw("proj", "proj").is_none());
    assert!(!host.panes().contains(&pane));
    assert_eq!(phase(&b), RecoveryPhase::Resuming, "the resume still held");
    go.send(()).unwrap();
    block_on(b.wait_for_sessions()).unwrap();
    assert_eq!(phase(&b), RecoveryPhase::Healthy);
}

// ---- drain and generation bumps ------------------------------------------------------

/// A death while a resume runs: the new run's server start waits for the old resume's
/// thread to end (which, on a generation already moved on, creates nothing that lasts).
#[test]
fn a_death_mid_run_waits_for_the_old_resume_before_starting_again() {
    let (_tmp, sb) = test_home();
    let (b, host) = tuned(&sb, 1, ResumeDispatch::Threads);
    launch(&b, ALPHA);
    let d = dir(&b, ALPHA);
    let go = host.hold_create_in(&d);
    host.crash("test crash");
    assert!(eventually(RECOVERY_WAIT, POLL, || !host.create_hold_waits_in(&d)));
    assert_eq!(phase(&b), RecoveryPhase::Resuming);
    host.clear();
    host.crash("again");
    // The new run asked for its server start and waits for the old thread.
    assert!(eventually(RECOVERY_WAIT, POLL, || phase(&b)
        == RecoveryPhase::Restarting));
    go.send(()).unwrap();
    block_on(b.wait_for_sessions()).unwrap();
    assert_eq!(phase(&b), RecoveryPhase::Healthy);
    let attempts = host.attempts();
    let create = format!("create {}", d.display());
    let old = attempts
        .iter()
        .position(|c| *c == create)
        .expect("the old create");
    let start = attempts.iter().position(|c| c == "start").expect("a start");
    assert!(old < start, "{attempts:?}");
    assert!(
        b.session_map().unwrap().get("proj", W).is_some(),
        "resumed anew"
    );
}

/// A resume of an earlier run still on its thread when a user restart's server start runs
/// (past the drain's bound): the start moved the generation on, so it creates nothing on
/// the new server and writes nothing.
#[test]
fn a_user_restarts_straggler_creates_nothing_on_the_new_server() {
    let (_tmp, sb) = test_home();
    let host = Arc::new(FakeHost::default());
    let b = backend(&sb, &host);
    launch(&b, ALPHA);
    let map = b.session_map().unwrap();
    let bound = map.get("proj", W).unwrap();
    host.remove_pane(&bound.pane());
    map.unbind("proj", W);
    let (se, st) = parts(&b);
    let (at_tx, at) = channel();
    let (go, go_rx) = channel::<()>();
    let (at_tx, go_rx) = (Mutex::new(at_tx), Mutex::new(go_rx));
    *lock(&se.test_hooks.steps_start) = Some(Box::new(move |_| {
        let _ = lock(&at_tx).send(());
        let _ = lock(&go_rx).recv();
    }));
    let resuming = {
        let (se, st) = (Arc::clone(&se), Arc::clone(&st));
        let generation = se.generation();
        std::thread::spawn(move || {
            se.resume_one(&st, &lane_key(ALPHA), generation, ResumeMode::Stored)
        })
    };
    at.recv_timeout(WAIT).expect("the resume reached its steps");
    let before = flags(&sb);
    host.clear();
    se.recovery_start(&st, true).expect("restarted");
    go.send(()).unwrap();
    assert_eq!(
        outcome(resuming.join().unwrap()),
        (ResumeOutcomeKind::Cancelled, false)
    );
    let attempts = host.attempts();
    assert!(
        !attempts.iter().any(|c| c.starts_with("create ")),
        "{attempts:?}"
    );
    assert_eq!(flags(&sb), before, "nothing written");
    assert!(map.get_raw("proj", W).is_none());
    assert!(!map.pending("proj", W));
}

/// Recovery's executor stops the resumes still running before the driver waits for them (a
/// user restart accepted while resumes run): the generation moves on there, so a resume held
/// mid-launch stops at its next step and creates nothing under the old generation, without
/// waiting for the server start's own move.
#[test]
fn the_executor_stops_a_running_resume_before_the_drain() {
    use keitora_core::recovery::driver::Executor as _;
    let (_tmp, sb) = test_home();
    let host = Arc::new(FakeHost::default());
    let b = backend(&sb, &host);
    launch(&b, ALPHA);
    let map = b.session_map().unwrap();
    let bound = map.get("proj", W).unwrap();
    host.remove_pane(&bound.pane());
    map.unbind("proj", W);
    let (se, st) = parts(&b);
    let (at_tx, at) = channel();
    let (go, go_rx) = channel::<()>();
    let (at_tx, go_rx) = (Mutex::new(at_tx), Mutex::new(go_rx));
    *lock(&se.test_hooks.steps_start) = Some(Box::new(move |_| {
        let _ = lock(&at_tx).send(());
        let _ = lock(&go_rx).recv();
    }));
    let before = se.generation();
    let resuming = {
        let (se, st) = (Arc::clone(&se), Arc::clone(&st));
        std::thread::spawn(move || se.resume_one(&st, &lane_key(ALPHA), before, ResumeMode::Stored))
    };
    at.recv_timeout(WAIT).expect("the resume reached its steps");
    let flags_before = flags(&sb);
    host.clear();
    // The executor as the driver holds it; its worker queue is never used here.
    let (worker, _jobs) = channel();
    let link = recovery::WorkerLink {
        sessions: Arc::downgrade(&se),
        state: Arc::downgrade(&st),
        worker,
    };
    let mut exec = recovery::GpuiExecutor::new(link, Arc::new(fake::SwitchHeadroom::default()));
    exec.stop_resumes();
    assert_ne!(se.generation(), before, "moved on before any start");
    go.send(()).unwrap();
    assert_eq!(
        outcome(resuming.join().unwrap()),
        (ResumeOutcomeKind::Cancelled, false)
    );
    let attempts = host.attempts();
    assert!(
        !attempts.iter().any(|c| c.starts_with("create ")),
        "{attempts:?}"
    );
    assert_eq!(flags(&sb), flags_before, "nothing written");
    assert!(map.get_raw("proj", W).is_none());
    assert!(!map.pending("proj", W));
}

/// A resume stopped after its bind on a server that went (its generation moved, the map's
/// clear already behind it, and no close works) still drops its own binding: nothing reads
/// the lane as running a pane that no longer exists, and the next resume launches.
#[test]
fn a_stopped_resume_drops_its_binding_even_when_its_close_fails() {
    let (_tmp, sb) = test_home();
    let (b, host) = tuned(&sb, 1, ResumeDispatch::Threads);
    launch(&b, ALPHA);
    let map = b.session_map().unwrap();
    let bound = map.get("proj", W).unwrap();
    host.remove_pane(&bound.pane());
    map.unbind("proj", W);
    let (se, st) = parts(&b);
    let (held, gate) = hold_watches(&se, &[W]);
    let resuming = {
        let (se, st) = (Arc::clone(&se), Arc::clone(&st));
        let generation = se.generation();
        std::thread::spawn(move || {
            se.resume_one(&st, &lane_key(ALPHA), generation, ResumeMode::Stored)
        })
    };
    held.recv_timeout(WAIT).expect("the resume bound its pane");
    assert!(map.get_raw("proj", W).is_some(), "bound, still pending");
    host.fail_close
        .store(true, std::sync::atomic::Ordering::SeqCst);
    se.bump_generation();
    gate.open();
    assert_eq!(
        outcome(resuming.join().unwrap()),
        (ResumeOutcomeKind::Cancelled, false)
    );
    assert!(
        host.attempts().iter().any(|c| c.starts_with("close ")),
        "{:?}",
        host.attempts()
    );
    assert!(map.get_raw("proj", W).is_none(), "its binding dropped");
    assert!(!map.pending("proj", W));
    host.fail_close
        .store(false, std::sync::atomic::Ordering::SeqCst);
    let next = se.resume_one(&st, &lane_key(ALPHA), se.generation(), ResumeMode::Stored);
    let (next, _) = outcome(next);
    assert!(
        !matches!(
            next,
            ResumeOutcomeKind::AlreadyRunning | ResumeOutcomeKind::Failed(_)
        ),
        "{next:?}"
    );
    assert!(map.get("proj", W).is_some(), "resumed anew");
}

/// A server gone moves the generation on before it forgets the panes, so a resume never
/// binds into the cleared map under the old generation.
#[test]
fn server_gone_moves_the_generation_before_clearing_the_map() {
    let (_tmp, sb) = test_home();
    let host = Arc::new(FakeHost::default());
    let b = backend(&sb, &host);
    launch(&b, ALPHA);
    let se = Arc::clone(b.sessions_for_test().unwrap());
    let before = se.generation();
    let (tx, rx) = channel();
    let tx = Mutex::new(tx);
    *lock(&se.test_hooks.gone_cleared) = Some(Box::new(move |se: &Sessions| {
        let _ = lock(&tx).send((se.generation(), se.map().is_empty()));
    }));
    host.crash("test crash");
    let (at_clear, cleared) = rx.recv_timeout(WAIT).expect("the server went");
    assert!(cleared);
    assert_ne!(at_clear, before, "moved on before the clear");
    block_on(b.wait_for_sessions()).unwrap();
}

/// The backend closing: the generation moves on first, so a resume still on its thread
/// stops at its next step (its pane closed, nothing bound), and the close waits for it;
/// recovery reads settled only once that thread ended.
#[test]
fn closing_the_backend_stops_a_running_resume_and_waits_for_it() {
    let (_tmp, sb) = test_home();
    let (b, host) = tuned(&sb, 1, ResumeDispatch::Threads);
    launch(&b, ALPHA);
    let b = Arc::new(b);
    let d = dir(&b, ALPHA);
    let go = host.hold_create_in(&d);
    host.crash("test crash");
    assert!(eventually(RECOVERY_WAIT, POLL, || !host.create_hold_waits_in(&d)));
    let se = Arc::clone(b.sessions_for_test().unwrap());
    let before = se.generation();
    host.clear();
    let closing = {
        let b = Arc::clone(&b);
        std::thread::spawn(move || b.close_recovery())
    };
    assert!(eventually(WAIT, POLL, || se.generation() != before));
    assert!(recovery(&b).closed() || eventually(WAIT, POLL, || recovery(&b).closed()));
    assert!(
        !crate::real::recovery_settled(&se),
        "a resume thread still runs"
    );
    go.send(()).unwrap();
    assert!(
        closing.join().unwrap(),
        "every resume thread ended within the wait"
    );
    assert_eq!(recovery(&b).handle.resume_threads().count(), 0);
    assert!(crate::real::recovery_settled(&se));
    let map = b.session_map().unwrap();
    assert!(map.get_raw("proj", W).is_none());
    assert!(!map.pending("proj", W));
    assert!(host.panes().is_empty(), "{:?}", host.panes());
    let calls = host.calls();
    assert!(
        calls
            .iter()
            .any(|c| *c == format!("create {}", d.display())),
        "{calls:?}"
    );
    assert!(calls.iter().any(|c| c.starts_with("close ")), "{calls:?}");
}

/// The backend closing while a resume waits for its agent to be seen (one that never shows):
/// the moved generation reaches the seen wait within a poll, so the close's wait for the
/// resume threads ends well inside its bound rather than at the seen cap.
#[test]
fn closing_the_backend_stops_a_resume_waiting_for_its_agent_at_once() {
    let (_tmp, sb) = test_home();
    let (b, host) = tuned(&sb, 1, ResumeDispatch::Threads);
    launch(&b, ALPHA);
    let b = Arc::new(b);
    let se = Arc::clone(b.sessions_for_test().unwrap());
    // Every agent the host runs is gone by the next pane list: no seen wait ever sees one.
    let weak = Arc::downgrade(&host);
    *lock(&host.on_every_list) = Some(Arc::new(move || {
        if let Some(host) = weak.upgrade() {
            host.forget_agents();
        }
    }));
    let before = se.poller().watched();
    host.crash("test crash");
    assert!(
        eventually(RECOVERY_WAIT, POLL, || se.poller().watched() > before),
        "the resume never began its seen wait"
    );
    assert_eq!(recovery(&b).handle.resume_threads().count(), 1);
    let started = std::time::Instant::now();
    assert!(
        b.close_recovery(),
        "every resume thread ended within the wait"
    );
    let took = started.elapsed();
    assert!(took < Duration::from_secs(2), "{took:?}");
    *lock(&host.on_every_list) = None;
    let map = b.session_map().unwrap();
    assert!(map.get_raw("proj", W).is_none());
    assert!(!map.pending("proj", W));
}

// ---- order ---------------------------------------------------------------------------

/// Every lane in the standard home, by resolved name then worktree, except the active
/// project's (`proj-core`), which come first.
const ACTIVE_FIRST: [Lane; 5] = [ALPHA, PROJ, OTHER, BRAVO, TOOLS];

/// Reconcile owes the active project's sessions first, the rest in the plan's order.
#[test]
fn reconcile_owes_the_active_projects_sessions_first() {
    let (_tmp, sb) = test_home();
    let host = Arc::new(FakeHost::default());
    let b = backend(&sb, &host);
    let entries: Vec<(&str, &str, Flag)> = [TOOLS, BRAVO, OTHER, PROJ, ALPHA]
        .iter()
        .map(|(_, key, wt)| (*key, *wt, LIVE))
        .collect();
    set_flags(&b, &entries);
    let (se, st) = parts(&b);
    let want: Vec<SessionKey> = ACTIVE_FIRST.iter().map(|l| lane_key(*l)).collect();
    match se.reconcile(&st, se.generation()) {
        ReconcileOutcome::NewGeneration { to_resume } => assert_eq!(to_resume, want),
        other => panic!("{other:?}"),
    }
}

/// One resume at a time, on the driver thread: the lanes resume in the reconciled order, the
/// active project's first.
#[test]
fn resumes_start_in_reconciled_order_active_project_first() {
    let (_tmp, sb) = test_home();
    let (b, host) = tuned(&sb, 1, ResumeDispatch::Inline);
    for lane in [TOOLS, BRAVO, OTHER, PROJ, ALPHA] {
        launch(&b, lane);
    }
    host.clear();
    host.crash("test crash");
    // The crash is heard on another thread: wait for every lane's new create, not for a map
    // that may still hold the old panes.
    let all_created = || create_order(&b, &host, &ACTIVE_FIRST).len() == ACTIVE_FIRST.len();
    assert!(eventually(RECOVERY_WAIT, POLL, all_created));
    block_on(b.wait_for_sessions()).unwrap();
    assert_eq!(phase(&b), RecoveryPhase::Healthy);
    let want: Vec<SessionKey> = ACTIVE_FIRST.iter().map(|l| lane_key(*l)).collect();
    assert_eq!(create_order(&b, &host, &ACTIVE_FIRST), want);
}

/// Focusing a queued session while another resume is held moves it ahead mid-run: the
/// driver reads the focus between resumes.
#[test]
fn focusing_a_queued_session_promotes_it_mid_run() {
    let (_tmp, sb) = test_home();
    let (b, host) = tuned(&sb, 1, ResumeDispatch::Threads);
    let lanes = [ALPHA, PROJ, OTHER];
    for lane in lanes {
        launch(&b, lane);
    }
    let holds: Vec<(std::path::PathBuf, std::sync::mpsc::Sender<()>)> = lanes
        .iter()
        .map(|l| {
            let d = dir(&b, *l);
            let tx = host.hold_create_in(&d);
            (d, tx)
        })
        .collect();
    host.crash("test crash");
    assert!(eventually(RECOVERY_WAIT, POLL, || holds
        .iter()
        .any(|(d, _)| !host.create_hold_waits_in(d))));
    let r = recovery(&b);
    let queue = r.handle.snapshot().queue;
    let last = queue.last().expect("a queue");
    assert_eq!(last.state, "queued", "{queue:?}");
    let target = SessionKey {
        project: last.project.clone(),
        worktree: last.worktree.clone(),
    };
    r.handle.focus(&target);
    assert!(
        eventually(WAIT, POLL, || {
            let queue = r.handle.snapshot().queue;
            let waiting: Vec<_> = queue.iter().filter(|q| q.state != "resuming").collect();
            let running = queue
                .iter()
                .any(|q| q.state == "resuming" && q.worktree == target.worktree);
            running
                || waiting
                    .first()
                    .is_some_and(|q| q.worktree == target.worktree)
        }),
        "{:?}",
        r.handle.snapshot().queue
    );
    for (_, tx) in holds {
        let _ = tx.send(());
    }
    block_on(b.wait_for_sessions()).unwrap();
    assert_eq!(phase(&b), RecoveryPhase::Healthy);
}
