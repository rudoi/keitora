//! The actions that stop a lane (terminate, stop-all, release, release-project, a quit
//! check, shutdown) against a launch in flight, on the fake host: each bumps the lane's
//! intent epoch in its own flag write and closes panes only after it, so a launch held at
//! any of its steps is cancelled and a committed pane is closed.

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::{Arc, Barrier, Mutex};

use futures::executor::block_on;
use keitora_core::locks::lock;
use keitora_surfaces::{BackendError, Sessions as _};

use super::fake::FakeHost;
use super::flags::Why;
use super::tests::{
    backend, flags, on_transcripts, outcome, parts, resumable, resume_as_runner, resume_on_thread,
    test_home, P, W, WAIT,
};
use super::*;
use crate::real::{Live, State};

/// `W` launched once, then its agent quit: still bound, its pane gone from the server's
/// list, so the next quit check unbinds it.
fn quit(sb: &keitora_test_home::TestHome) -> (Live, Arc<FakeHost>) {
    let (b, host) = on_transcripts(sb);
    block_on(b.session_launch(P, W, false)).unwrap();
    let bound = b.session_map().unwrap().get("proj", W).unwrap();
    host.remove_pane(&bound.pane());
    host.clear();
    (b, host)
}

// ---- a pause point -------------------------------------------------------------------

/// The test's side of a pause: told when the paused thread got there, and lets it go on.
struct Pause {
    at: Receiver<()>,
    go: Sender<()>,
}

impl Pause {
    /// Wait until the paused thread is there.
    fn reached(&self, what: &str) {
        self.at
            .recv_timeout(WAIT)
            .unwrap_or_else(|_| panic!("never reached {what}"));
    }

    fn release(&self) {
        let _ = self.go.send(());
    }
}

/// A closure that stops the thread calling it until the test lets it go, and the test's
/// side of it.
fn pause() -> (Arc<dyn Fn() + Send + Sync>, Pause) {
    let (at_tx, at) = channel();
    let (go, go_rx) = channel();
    let (at_tx, go_rx) = (Mutex::new(at_tx), Mutex::new(go_rx));
    let stop = Arc::new(move || {
        let _ = lock(&at_tx).send(());
        let _ = lock(&go_rx).recv();
    });
    (stop, Pause { at, go })
}

/// Where a launch is held while an action runs.
#[derive(Clone, Copy, Debug)]
enum Point {
    /// Inside its create, before the pane is made.
    Create,
    /// At its first pane list read: waiting to see its agent.
    Seen,
    /// At the early-exit watch's first look, with its pane bound (the lane still pending).
    MidWatch,
    /// Right before its commit.
    BeforeCommit,
}

const POINTS: [Point; 4] = [
    Point::Create,
    Point::Seen,
    Point::MidWatch,
    Point::BeforeCommit,
];

impl Point {
    /// Hold the next launch here; the test's side of the hold.
    fn arm(self, host: &FakeHost, se: &Sessions) -> Pause {
        let (stop, pause) = pause();
        match self {
            Point::Create => *lock(&host.on_create) = Some(Box::new(move || stop())),
            Point::Seen => *lock(&host.on_list) = Some(Box::new(move || stop())),
            Point::MidWatch => {
                // The first read is the seen wait's; the second is the watch's first, after
                // the bind. Only that one holds.
                let reads = AtomicUsize::new(0);
                *lock(&host.on_every_list) = Some(Arc::new(move || {
                    if reads.fetch_add(1, Ordering::SeqCst) + 1 == 2 {
                        stop();
                    }
                }));
            }
            Point::BeforeCommit => {
                *lock(&se.test_hooks.before_commit) = Some(Box::new(move |_| stop()));
            }
        }
        pause
    }
}

// ---- the actions ---------------------------------------------------------------------

/// An action that stops `W` (all but the quit check, which needs its own staging).
#[derive(Clone, Copy, Debug, PartialEq)]
enum Actor {
    Terminate,
    StopAll,
    Release,
    ReleaseProject,
    Shutdown,
}

const ACTORS: [Actor; 5] = [
    Actor::Terminate,
    Actor::StopAll,
    Actor::Release,
    Actor::ReleaseProject,
    Actor::Shutdown,
];

impl Actor {
    /// Run the action on the calling thread, as its own caller would.
    fn act(self, se: &Sessions, st: &State) {
        match self {
            Actor::Terminate => se.terminate(st, P, W),
            Actor::StopAll => se.stop_all(st),
            Actor::Release => se.release(st, "proj", W),
            Actor::ReleaseProject => se.release_project(st, "proj"),
            Actor::Shutdown => se.shutdown(st),
        }
        .unwrap_or_else(|e| panic!("{self:?}: {e:?}"));
    }
}

/// What a lane looks like once a resume of it came to nothing: no pane on the host or in
/// the map, the lane free; its flag not live (a shutdown leaves the flag as it was, live,
/// for the next start); a terminate's flag terminated.
fn assert_stopped(b: &Live, host: &FakeHost, sb: &keitora_test_home::TestHome, why: &str) {
    let map = b.session_map().unwrap();
    assert!(
        map.get_raw("proj", W).is_none(),
        "{why}: {:?}",
        map.get_raw("proj", W)
    );
    assert!(!map.pending("proj", W), "{why}");
    assert!(host.panes().is_empty(), "{why}: {:?}", host.panes());
    let flag = flags(sb).get("proj", W);
    if why.contains("Shutdown") {
        assert!(flag.live, "{why}: a shutdown keeps the flags");
    } else {
        assert!(!flag.live, "{why}");
    }
    assert_eq!(flag.terminated, why.contains("Terminate"), "{why}");
}

/// `actor` run on this thread while a resume of `W` is held at `point` on its own.
fn stop_during(actor: Actor, point: Point) {
    let (_tmp, sb) = test_home();
    let (b, host) = resumable(&sb, &[W]);
    let (se, st) = parts(&b);
    let held = point.arm(&host, &se);
    let resuming = resume_on_thread(&b, W);
    held.reached(&format!("{point:?}"));
    actor.act(&se, &st);
    held.release();
    let why = format!("{actor:?} at {point:?}");
    assert_eq!(
        outcome(resuming.join().unwrap()),
        (ResumeOutcomeKind::Cancelled, false),
        "{why}"
    );
    *lock(&host.on_every_list) = None;
    assert_stopped(&b, &host, &sb, &why);
}

/// A terminate while a resume is held at any step: no pane, the flag terminated and not
/// live, the resume cancelled.
#[test]
fn a_terminate_during_a_resume_cancels_it_at_every_step() {
    POINTS
        .into_iter()
        .for_each(|p| stop_during(Actor::Terminate, p));
}

/// A stop of every pane while a resume is held at any step cancels it.
#[test]
fn a_stop_all_during_a_resume_cancels_it_at_every_step() {
    POINTS
        .into_iter()
        .for_each(|p| stop_during(Actor::StopAll, p));
}

/// A release from another thread (the backend worker's, as a removed worktree's) while a
/// resume is held at any step cancels it.
#[test]
fn a_release_from_another_thread_during_a_resume_cancels_it_at_every_step() {
    POINTS
        .into_iter()
        .for_each(|p| stop_during(Actor::Release, p));
}

/// A project's release while a resume of one of its lanes is held at any step cancels it,
/// although the lane, pending, is not among the settled bindings.
#[test]
fn a_release_project_during_a_resume_cancels_it_at_every_step() {
    POINTS
        .into_iter()
        .for_each(|p| stop_during(Actor::ReleaseProject, p));
}

/// A shutdown while a resume is held at any step cancels it, leaving the flags for the next
/// start.
#[test]
fn a_shutdown_during_a_resume_cancels_it_at_every_step() {
    POINTS
        .into_iter()
        .for_each(|p| stop_during(Actor::Shutdown, p));
}

/// A quit check that unbound `W` and is held before its flag write; a resume claims the
/// freed lane and is held at `point`; then the check writes. The resume read the flag live
/// before the write, so the write's bump cancels it.
fn quit_during(point: Point) {
    let (_tmp, sb) = test_home();
    let (b, host) = quit(&sb);
    let (se, st) = parts(&b);
    let (stop, quit_held) = pause();
    *lock(&se.test_hooks.quit_unbound) = Some(Box::new(move |_| stop()));
    let checking = {
        let (se, st) = (Arc::clone(&se), Arc::clone(&st));
        std::thread::spawn(move || se.check_quit(&st))
    };
    quit_held.reached("the quit check's unbind");
    assert!(b.session_map().unwrap().get_raw("proj", W).is_none());
    assert!(flags(&sb).get("proj", W).live, "not written yet");
    let held = point.arm(&host, &se);
    let resuming = resume_on_thread(&b, W);
    held.reached(&format!("{point:?}"));
    quit_held.release();
    checking.join().unwrap();
    held.release();
    let why = format!("quit at {point:?}");
    assert_eq!(
        outcome(resuming.join().unwrap()),
        (ResumeOutcomeKind::Cancelled, false),
        "{why}"
    );
    *lock(&host.on_every_list) = None;
    assert_stopped(&b, &host, &sb, &why);
}

/// A quit check whose write lands while a resume of the quit lane is held at any step
/// cancels it.
#[test]
fn a_quit_check_during_a_resume_cancels_it_at_every_step() {
    POINTS.into_iter().for_each(quit_during);
}

/// Each action run just after a resume committed closes the committed pane (a shutdown's
/// server stop takes it), and the lane is left as the action leaves it.
#[test]
fn an_action_just_after_a_commit_closes_the_committed_pane() {
    for actor in ACTORS {
        let (_tmp, sb) = test_home();
        let (b, host) = resumable(&sb, &[W]);
        let (se, st) = parts(&b);
        assert_eq!(
            outcome(resume_as_runner(&b, W, ResumeMode::Stored)),
            (ResumeOutcomeKind::Resumed, false)
        );
        let committed = b.session_map().unwrap().get("proj", W).unwrap();
        assert_eq!(host.panes(), [committed.pane()]);
        host.clear();
        actor.act(&se, &st);
        let why = format!("{actor:?} after the commit");
        if actor == Actor::Shutdown {
            assert_eq!(host.calls(), ["stop"], "{why}");
        } else {
            assert_eq!(
                host.calls(),
                [format!("close {}", committed.pane_id)],
                "{why}"
            );
        }
        assert_stopped(&b, &host, &sb, &why);
    }
}

// ---- write before close --------------------------------------------------------------

/// `actor` racing a launch's commit, again and again: whichever goes first, no pane is left
/// bound under a flag that is not live.
fn race_commit(actor: Actor) {
    const ROUNDS: usize = 300;
    let (_tmp, sb) = test_home();
    let host = Arc::new(FakeHost::default());
    let b = backend(&sb, &host);
    let (se, st) = parts(&b);
    let map = b.session_map().unwrap();
    let (mut committed, mut stopped) = (0, 0);
    for round in 0..ROUNDS {
        let both = Arc::new(Barrier::new(2));
        let at_commit = Arc::clone(&both);
        *lock(&se.test_hooks.before_commit) = Some(Box::new(move |_| {
            at_commit.wait();
        }));
        let acting = {
            let (se, st) = (Arc::clone(&se), Arc::clone(&st));
            std::thread::spawn(move || {
                both.wait();
                actor.act(&se, &st);
            })
        };
        match block_on(b.session_launch(P, W, true)) {
            Ok(_) => committed += 1,
            Err(BackendError::Unavailable(m)) if m.contains("while it started") => stopped += 1,
            Err(e) => panic!("round {round}: {e:?}"),
        }
        acting.join().unwrap();
        let why = format!("{actor:?}, round {round}");
        assert!(map.get_raw("proj", W).is_none(), "{why}");
        assert!(!map.pending("proj", W), "{why}");
        assert!(host.panes().is_empty(), "{why}: {:?}", host.panes());
        assert!(!flags(&sb).get("proj", W).live, "{why}");
    }
    assert_eq!(committed + stopped, ROUNDS);
}

/// A release racing a launch's commit never leaves a bound pane under a flag not live.
#[test]
fn a_release_racing_a_commit_never_leaves_a_pane_under_a_dead_flag() {
    race_commit(Actor::Release);
}

/// A stop of every pane racing a launch's commit never leaves a bound pane under a flag
/// not live.
#[test]
fn a_stop_all_racing_a_commit_never_leaves_a_pane_under_a_dead_flag() {
    race_commit(Actor::StopAll);
}

// ---- the actions' own writes ---------------------------------------------------------

/// A project's release stops a lane of it that is mid-launch (which its settled bindings
/// leave out): its flag cleared and its intent bumped, its pane left to its launch to
/// close. Its settled lanes are closed; another project's lane is untouched.
#[test]
fn release_project_reaches_a_pending_lane() {
    let (_tmp, sb) = test_home();
    let host = Arc::new(FakeHost::default());
    let b = backend(&sb, &host);
    block_on(b.session_launch(P, W, false)).unwrap();
    block_on(b.session_launch(P, "proj", false)).unwrap();
    block_on(b.session_launch("shared-tools", "bravo", false)).unwrap();
    let (se, st) = parts(&b);
    let map = b.session_map().unwrap();
    let pending = map.get("proj", W).unwrap();
    let settled = map.get("proj", "proj").unwrap();
    let read = se.store.read_lane("proj", W);
    map.set_pending("proj", W, true);
    assert!(!map.all().iter().any(|((k, w), _)| k == "proj" && w == W));
    host.clear();
    se.release_project(&st, "proj").unwrap();
    assert_eq!(read.epoch.stale(), Some(Why::Release));
    let f = flags(&sb);
    assert!(!f.get("proj", W).live);
    assert!(!f.get("proj", "proj").live);
    assert!(f.get("shared-tools", "bravo").live);
    assert_eq!(host.calls(), [format!("close {}", settled.pane_id)]);
    assert_eq!(
        map.get_raw("proj", W),
        Some(pending),
        "its launch's to close"
    );
    map.set_pending("proj", W, false);
}

/// A stop of every pane clears every lane's live flag, a lane mid-launch included, and
/// bumps it; the settled panes are closed, the pending one left to its launch.
#[test]
fn stop_all_clears_every_live_flag_including_pending_lanes() {
    let (_tmp, sb) = test_home();
    let host = Arc::new(FakeHost::default());
    let b = backend(&sb, &host);
    block_on(b.session_launch(P, W, false)).unwrap();
    block_on(b.session_launch("shared-tools", "bravo", false)).unwrap();
    let (se, st) = parts(&b);
    let map = b.session_map().unwrap();
    let pending = map.get("proj", W).unwrap();
    let settled = map.get("shared-tools", "bravo").unwrap();
    let reads = [
        se.store.read_lane("proj", W),
        se.store.read_lane("shared-tools", "bravo"),
    ];
    map.set_pending("proj", W, true);
    host.clear();
    se.stop_all(&st).unwrap();
    for read in &reads {
        assert_eq!(read.epoch.stale(), Some(Why::StopAll));
    }
    let f = flags(&sb);
    assert!(!f.get("proj", W).live);
    assert!(!f.get("shared-tools", "bravo").live);
    assert!(f.to_resume().is_empty());
    assert_eq!(host.calls(), [format!("close {}", settled.pane_id)]);
    assert_eq!(map.get_raw("proj", W), Some(pending));
    map.set_pending("proj", W, false);
}

/// A real terminate, from another thread, between a user launch's claim and its first
/// write stands: the launch writes nothing over it and opens no pane.
#[test]
fn a_terminate_between_a_claim_and_the_first_write_keeps_terminated() {
    let (_tmp, sb) = test_home();
    let (b, host) = resumable(&sb, &[W]);
    let (se, st) = parts(&b);
    let actor = Arc::clone(&se);
    *lock(&se.test_hooks.steps_start) = Some(Box::new(move |_| {
        let (se, st) = (Arc::clone(&actor), Arc::clone(&st));
        std::thread::spawn(move || Actor::Terminate.act(&se, &st))
            .join()
            .unwrap();
    }));
    match block_on(b.session_launch(P, W, false)) {
        Err(BackendError::Unavailable(m)) => {
            assert_eq!(m, format!("@{W} was terminated while it started"))
        }
        other => panic!("not stopped: {other:?}"),
    }
    assert_eq!(
        flags(&sb).get("proj", W),
        Flag {
            live: false,
            terminated: true
        }
    );
    assert!(host.attempts().is_empty(), "{:?}", host.attempts());
    let map = b.session_map().unwrap();
    assert!(map.get_raw("proj", W).is_none());
    assert!(!map.pending("proj", W));
}

/// A release whose close fails still writes the flag, then answers the close's failure.
#[test]
fn a_release_answers_its_close_failure_after_the_write() {
    let (_tmp, sb) = test_home();
    let host = Arc::new(FakeHost::default());
    let b = backend(&sb, &host);
    block_on(b.session_launch(P, W, false)).unwrap();
    let (se, st) = parts(&b);
    let read = se.store.read_lane("proj", W);
    host.fail_close.store(true, Ordering::SeqCst);
    assert!(matches!(
        se.release(&st, "proj", W),
        Err(BackendError::Failed(_))
    ));
    host.fail_close.store(false, Ordering::SeqCst);
    assert!(!flags(&sb).get("proj", W).live, "written before the close");
    assert_eq!(read.epoch.stale(), Some(Why::Release));
}

/// A release whose flag write fails still closes the pane, then answers the write's
/// failure.
#[test]
fn a_release_whose_write_fails_still_closes() {
    let (_tmp, sb) = test_home();
    let host = Arc::new(FakeHost::default());
    let b = backend(&sb, &host);
    block_on(b.session_launch(P, W, false)).unwrap();
    let (se, st) = parts(&b);
    let bound = b.session_map().unwrap().get("proj", W).unwrap();
    let read = se.store.read_lane("proj", W);
    // The flag file is a folder now: the atomic write's rename onto it fails.
    let file = se.store.path().to_path_buf();
    std::fs::remove_file(&file).unwrap();
    std::fs::create_dir(&file).unwrap();
    host.clear();
    let released = se.release(&st, "proj", W);
    std::fs::remove_dir(&file).unwrap();
    assert!(
        matches!(released, Err(BackendError::Failed(_))),
        "{released:?}"
    );
    assert_eq!(host.calls(), [format!("close {}", bound.pane_id)]);
    assert!(b.session_map().unwrap().get_raw("proj", W).is_none());
    assert_eq!(read.epoch.stale(), Some(Why::Release), "the bump stands");
}
