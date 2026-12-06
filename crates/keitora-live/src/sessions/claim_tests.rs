//! A launch's claim on its lane, its checks between steps, its abort path and its checked
//! commit, on the fake host. An action that stops a lane is played by bumping the lane's
//! intent epoch through the flag store, as the action's own flag write does.

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;

use futures::executor::block_on;
use keitora_core::locks::lock;
use keitora_surfaces::{BackendError, Sessions as _};

use super::fake::FakeHost;
use super::flags::{Lanes, Why};
use super::map::Holder;
use super::moved::MovedChoice;
use super::tests::{
    flags, key, lane_folder, on_transcripts, outcome, parts, resumable, resume_as_runner,
    set_flags, test_home, LIVE, P, POLL, W, WAIT,
};
use super::*;
use crate::real::Live;
use crate::test_util::{eventually, unavailable};

/// Stop `W` as an action does: bump its intent epoch and, in the same flag write, clear its
/// live flag (and set its terminated flag for a terminate).
fn stop_lane(se: &Sessions, why: Why) {
    se.store
        .stop_lanes(Lanes::One("proj", W), why, |f| {
            let now = f.get("proj", W);
            let flag = Flag {
                live: false,
                terminated: now.terminated || why == Why::Terminate,
            };
            f.set("proj", W, flag);
        })
        .unwrap();
}

/// The resume came to nothing: no pane on the host or in the map, the lane free, and its
/// flag not live.
fn assert_left_nothing(b: &Live, host: &FakeHost, sb: &keitora_test_home::TestHome) {
    let map = b.session_map().unwrap();
    assert!(
        map.get_raw("proj", W).is_none(),
        "{:?}",
        map.get_raw("proj", W)
    );
    assert!(!map.pending("proj", W));
    assert!(host.panes().is_empty(), "{:?}", host.panes());
    assert!(!flags(sb).get("proj", W).live);
}

/// The resume store's row of `W`, as text.
fn row(se: &Sessions) -> String {
    format!("{:?}", se.resume_store().row(&key(W)))
}

fn closes_of(host: &FakeHost, pane: &str) -> usize {
    let want = format!("close {pane}");
    host.calls().iter().filter(|c| **c == want).count()
}

fn creates(host: &FakeHost) -> usize {
    host.attempts()
        .iter()
        .filter(|c| c.starts_with("create"))
        .count()
}

// ---- the claim -----------------------------------------------------------------------

/// A user launch or restart that loses its lane's claim is refused, saying who holds it,
/// with nothing changed: not the flag, not the stored conversation, no pane. A launch
/// refused after it claimed releases the lane.
#[test]
fn a_launch_that_loses_the_claim_changes_nothing() {
    let (_tmp, sb) = test_home();
    let (b, host) = on_transcripts(&sb);
    block_on(b.session_launch(P, W, false)).unwrap();
    block_on(b.session_terminate(P, W)).unwrap();
    let (se, _) = parts(&b);
    let map = b.session_map().unwrap();
    let before = (flags(&sb).get("proj", W), row(&se));
    assert!(before.0.terminated);
    host.clear();
    let generation = se.generation();
    let resume = map
        .try_claim("proj", W, Holder::Resume { generation })
        .unwrap();
    let resuming = format!("{}: @{W} is being resumed", recovery::RECOVERING);
    // A fresh launch would clear the terminated flag and the stored conversation.
    assert_eq!(
        unavailable(block_on(b.session_launch(P, W, true))),
        resuming
    );
    assert_eq!(
        unavailable(block_on(b.session_restart(P, W, true))),
        resuming
    );
    drop(resume);
    let launch = map.try_claim("proj", W, Holder::Launch).unwrap();
    assert_eq!(
        unavailable(block_on(b.session_launch(P, W, true))),
        format!("@{W} is already starting")
    );
    drop(launch);
    assert_eq!((flags(&sb).get("proj", W), row(&se)), before);
    assert!(host.attempts().is_empty(), "{:?}", host.attempts());
    // Claimed, then refused (a terminated lane's restart): the lane is released.
    assert!(matches!(
        block_on(b.session_restart(P, W, false)),
        Err(BackendError::Invalid(_))
    ));
    assert!(!map.pending("proj", W));
}

// ---- a resume that lost its claim ------------------------------------------------------

/// A user launch of `W` held inside its create on the session worker (so the lane is
/// pending); its result once released.
fn held_user_launch(
    b: &Live,
    host: &FakeHost,
    fresh: bool,
) -> (
    std::sync::mpsc::Sender<()>,
    std::thread::JoinHandle<Result<u64, BackendError>>,
) {
    let dir = lane_folder(b, "proj", W);
    let release = host.hold_create_in(&dir);
    let launch = b.session_launch(P, W, fresh);
    let launching = std::thread::spawn(move || block_on(launch));
    assert!(eventually(WAIT, POLL, || !host.create_hold_waits_in(&dir)));
    assert!(b.session_map().unwrap().pending("proj", W));
    (release, launching)
}

/// A resume that loses to a pending user launch which then fails launches the lane itself
/// once the launch let go (never counted settled while nothing runs).
#[test]
fn a_resume_losing_to_a_launch_that_fails_launches_the_lane_itself() {
    let (_tmp, sb) = test_home();
    let (b, host) = resumable(&sb, &[W]);
    let (se, _) = parts(&b);
    // The user's fresh start exits at once, so it fails.
    host.exit_after_lists_in(&lane_folder(&b, "proj", W), [0]);
    let (release, launching) = held_user_launch(&b, &host, true);
    // The launch goes on only once the resume waits for it.
    *lock(&se.test_hooks.lost_claim) = Some(Box::new(move |_| release.send(()).unwrap()));
    let resumed = outcome(resume_as_runner(&b, W, ResumeMode::Stored)).0;
    assert!(
        launching.join().unwrap().is_err(),
        "the user's launch failed"
    );
    assert!(
        matches!(
            resumed,
            ResumeOutcomeKind::Resumed
                | ResumeOutcomeKind::Continued
                | ResumeOutcomeKind::StartedFresh
        ),
        "{resumed:?}"
    );
    let map = b.session_map().unwrap();
    assert!(map.get("proj", W).is_some(), "the resume's own pane");
    assert!(flags(&sb).get("proj", W).live);
}

/// A resume that loses to a pending user launch which then succeeds reports it running,
/// leaving its pane alone.
#[test]
fn a_resume_losing_to_a_launch_that_succeeds_is_already_running() {
    let (_tmp, sb) = test_home();
    let (b, host) = resumable(&sb, &[W]);
    let (se, _) = parts(&b);
    let (release, launching) = held_user_launch(&b, &host, false);
    *lock(&se.test_hooks.lost_claim) = Some(Box::new(move |_| release.send(()).unwrap()));
    assert_eq!(
        outcome(resume_as_runner(&b, W, ResumeMode::Stored)),
        (ResumeOutcomeKind::AlreadyRunning, false)
    );
    let gen = launching.join().unwrap().unwrap();
    assert_eq!(b.session_map().unwrap().get("proj", W).unwrap().gen, gen);
    assert_eq!(creates(&host), 1, "{:?}", host.attempts());
}

/// A resume's generation that moves while it waits for the lane makes it stale: nothing
/// touched, nothing reported.
#[test]
fn a_generation_moved_during_the_lost_claim_wait_drops_the_resume() {
    let (_tmp, sb) = test_home();
    let (b, host) = resumable(&sb, &[W]);
    let (se, _) = parts(&b);
    let map = b.session_map().unwrap();
    map.set_pending("proj", W, true);
    *lock(&se.test_hooks.lost_claim) = Some(Box::new(|se: &Sessions| {
        se.bump_generation();
    }));
    assert_eq!(resume_as_runner(&b, W, ResumeMode::Stored), None);
    assert!(map.pending("proj", W), "the other launch still holds it");
    map.set_pending("proj", W, false);
    assert!(host.attempts().is_empty(), "{:?}", host.attempts());
}

// ---- a stop during a resume ----------------------------------------------------------

/// An action that stops the lane while a resume is held inside its create: the new pane is
/// closed before anything else, and the resume is cancelled.
#[test]
fn a_stop_while_a_resume_is_held_at_create_cancels_it() {
    let (_tmp, sb) = test_home();
    let (b, host) = resumable(&sb, &[W]);
    let (se, _) = parts(&b);
    let actor = Arc::clone(&se);
    *lock(&host.on_create) = Some(Box::new(move || stop_lane(&actor, Why::Release)));
    assert_eq!(
        outcome(resume_as_runner(&b, W, ResumeMode::Stored)),
        (ResumeOutcomeKind::Cancelled, false)
    );
    assert_eq!(creates(&host), 1);
    assert!(host.runs().is_empty(), "no agent ran: {:?}", host.runs());
    assert_left_nothing(&b, &host, &sb);
}

/// An action that stops the lane as the resume sees its agent: the pane, bound once seen,
/// is closed and unbound right after the bind.
#[test]
fn a_stop_while_a_resume_waits_to_see_its_agent_cancels_it() {
    let (_tmp, sb) = test_home();
    let (b, host) = resumable(&sb, &[W]);
    let (se, _) = parts(&b);
    let actor = Arc::clone(&se);
    *lock(&host.on_list) = Some(Box::new(move || stop_lane(&actor, Why::Terminate)));
    assert_eq!(
        outcome(resume_as_runner(&b, W, ResumeMode::Stored)),
        (ResumeOutcomeKind::Cancelled, false)
    );
    assert_left_nothing(&b, &host, &sb);
    assert!(
        flags(&sb).get("proj", W).terminated,
        "the stop's write stands"
    );
}

/// An action that stops the lane during the early-exit watch: the watch ends at its next
/// look, and the bound pane is closed and unbound.
#[test]
fn a_stop_mid_watch_cancels_the_resume_within_a_look() {
    let (_tmp, sb) = test_home();
    let (b, host) = resumable(&sb, &[W]);
    let (se, _) = parts(&b);
    let (actor, map) = (Arc::clone(&se), b.session_map().unwrap());
    let reads = Arc::new(AtomicUsize::new(0));
    let (count, watching) = (Arc::clone(&reads), Arc::new(AtomicUsize::new(0)));
    let saw = Arc::clone(&watching);
    // The first read is the seen wait's; the second is the watch's first, after the bind.
    *lock(&host.on_every_list) = Some(Arc::new(move || {
        if count.fetch_add(1, Ordering::SeqCst) + 1 == 2 {
            saw.store(
                map.get_raw("proj", W).map_or(0, |b| b.gen) as usize,
                Ordering::SeqCst,
            );
            stop_lane(&actor, Why::StopAll);
        }
    }));
    assert_eq!(
        outcome(resume_as_runner(&b, W, ResumeMode::Stored)),
        (ResumeOutcomeKind::Cancelled, false)
    );
    *lock(&host.on_every_list) = None;
    assert!(watching.load(Ordering::SeqCst) > 0, "stopped while bound");
    assert_eq!(reads.load(Ordering::SeqCst), 2, "no read after the stop");
    assert_left_nothing(&b, &host, &sb);
}

/// An action that stops the lane just before the resume's commit: the commit writes
/// nothing, and the pane is closed and unbound.
#[test]
fn a_stop_just_before_the_commit_cancels_the_resume() {
    let (_tmp, sb) = test_home();
    let (b, host) = resumable(&sb, &[W]);
    let (se, _) = parts(&b);
    *lock(&se.test_hooks.before_commit) = Some(Box::new(|se: &Sessions| {
        stop_lane(se, Why::Quit);
    }));
    assert_eq!(
        outcome(resume_as_runner(&b, W, ResumeMode::Stored)),
        (ResumeOutcomeKind::Cancelled, false)
    );
    assert_left_nothing(&b, &host, &sb);
    // The stop's own write is the last (it clears the saved pane): none recorded over it.
    assert_eq!(se.store.flags().pane("proj", W), None);
}

/// An action that stops the lane after the commit finds the committed pane in place (its
/// own close takes it).
#[test]
fn a_stop_after_the_commit_leaves_the_committed_pane() {
    let (_tmp, sb) = test_home();
    let (b, host) = resumable(&sb, &[W]);
    let (se, _) = parts(&b);
    assert_eq!(
        outcome(resume_as_runner(&b, W, ResumeMode::Stored)),
        (ResumeOutcomeKind::Resumed, false)
    );
    stop_lane(&se, Why::Release);
    let map = b.session_map().unwrap();
    let bound = map.get("proj", W).expect("settled and bound");
    assert_eq!(host.panes(), [bound.pane()]);
    assert!(!map.pending("proj", W));
}

// ---- a moved generation --------------------------------------------------------------

/// A resume whose generation moves before its create creates nothing and writes nothing.
#[test]
fn a_resume_whose_generation_moves_before_create_creates_nothing() {
    let (_tmp, sb) = test_home();
    let (b, host) = resumable(&sb, &[W]);
    let (se, _) = parts(&b);
    *lock(&se.test_hooks.steps_start) = Some(Box::new(|se: &Sessions| {
        se.bump_generation();
    }));
    let before = std::fs::read_to_string(se.store.path()).unwrap();
    assert_eq!(
        outcome(resume_as_runner(&b, W, ResumeMode::Stored)),
        (ResumeOutcomeKind::Cancelled, false)
    );
    assert!(host.attempts().is_empty(), "{:?}", host.attempts());
    assert_eq!(std::fs::read_to_string(se.store.path()).unwrap(), before);
    assert!(!b.session_map().unwrap().pending("proj", W));
}

/// A resume whose generation moves just before its commit writes nothing and closes its
/// pane.
#[test]
fn a_resume_whose_generation_moves_at_commit_writes_nothing() {
    let (_tmp, sb) = test_home();
    let (b, host) = resumable(&sb, &[W]);
    let (se, _) = parts(&b);
    *lock(&se.test_hooks.before_commit) = Some(Box::new(|se: &Sessions| {
        se.bump_generation();
    }));
    let before = std::fs::read_to_string(se.store.path()).unwrap();
    assert_eq!(
        outcome(resume_as_runner(&b, W, ResumeMode::Stored)),
        (ResumeOutcomeKind::Cancelled, false)
    );
    assert_eq!(std::fs::read_to_string(se.store.path()).unwrap(), before);
    let map = b.session_map().unwrap();
    assert!(map.get_raw("proj", W).is_none());
    assert!(!map.pending("proj", W));
    assert!(host.panes().is_empty(), "{:?}", host.panes());
    assert!(flags(&sb).get("proj", W).live, "still owed to recovery");
}

// ---- a user launch's first write, and a restart's abort ------------------------------

/// A terminate between a restart's claim and its first write stands: the restart writes
/// nothing over it, opens no pane, closes the lane's old one, and says why.
#[test]
fn a_stop_before_the_first_write_keeps_terminated() {
    let (_tmp, sb) = test_home();
    let (b, host) = on_transcripts(&sb);
    block_on(b.session_launch(P, W, false)).unwrap();
    let (se, _) = parts(&b);
    let old = b.session_map().unwrap().get("proj", W).unwrap();
    host.clear();
    *lock(&se.test_hooks.steps_start) = Some(Box::new(|se: &Sessions| {
        stop_lane(se, Why::Terminate);
    }));
    assert_eq!(
        unavailable(block_on(b.session_restart(P, W, false))),
        format!("@{W} was terminated while it started")
    );
    assert_eq!(
        flags(&sb).get("proj", W),
        Flag {
            live: false,
            terminated: true
        }
    );
    assert_eq!(creates(&host), 0, "{:?}", host.attempts());
    assert_eq!(closes_of(&host, &old.pane_id), 1);
    let map = b.session_map().unwrap();
    assert!(map.get_raw("proj", W).is_none());
    assert!(!map.pending("proj", W));
    assert!(host.panes().is_empty(), "{:?}", host.panes());
}

/// A restart stopped after its create but before it closed the lane's old pane closes both
/// panes; neither stays bound.
#[test]
fn a_restart_stopped_before_close_old_closes_the_old_pane_too() {
    let (_tmp, sb) = test_home();
    let (b, host) = on_transcripts(&sb);
    block_on(b.session_launch(P, W, false)).unwrap();
    let (se, _) = parts(&b);
    let old = b.session_map().unwrap().get("proj", W).unwrap();
    host.clear();
    let actor = Arc::clone(&se);
    *lock(&host.on_create) = Some(Box::new(move || stop_lane(&actor, Why::Release)));
    assert_eq!(
        unavailable(block_on(b.session_restart(P, W, false))),
        format!("@{W} was released while it started")
    );
    let closes: Vec<_> = host
        .calls()
        .into_iter()
        .filter(|c| c.starts_with("close"))
        .collect();
    assert_eq!(closes.len(), 2, "{closes:?}");
    assert_eq!(closes_of(&host, &old.pane_id), 1);
    assert!(host.runs().is_empty(), "{:?}", host.runs());
    let map = b.session_map().unwrap();
    assert!(map.get_raw("proj", W).is_none());
    assert!(!map.pending("proj", W));
    assert!(host.panes().is_empty(), "{:?}", host.panes());
}

/// A restart stopped after it closed the old pane closes only its new one (the old one is
/// not closed twice); no binding is left to a closed pane.
#[test]
fn a_restart_stopped_after_close_old_closes_only_its_new_pane() {
    let (_tmp, sb) = test_home();
    let (b, host) = on_transcripts(&sb);
    block_on(b.session_launch(P, W, false)).unwrap();
    let (se, _) = parts(&b);
    let old = b.session_map().unwrap().get("proj", W).unwrap();
    host.clear();
    let actor = Arc::clone(&se);
    *lock(&host.on_list) = Some(Box::new(move || stop_lane(&actor, Why::Release)));
    assert_eq!(
        unavailable(block_on(b.session_restart(P, W, false))),
        format!("@{W} was released while it started")
    );
    assert_eq!(closes_of(&host, &old.pane_id), 1, "{:?}", host.calls());
    let closes = host
        .calls()
        .into_iter()
        .filter(|c| c.starts_with("close"))
        .count();
    assert_eq!(closes, 2, "the old pane by the restart, then its own");
    let map = b.session_map().unwrap();
    assert!(map.get_raw("proj", W).is_none());
    assert!(!map.pending("proj", W));
    assert!(host.panes().is_empty(), "{:?}", host.panes());
}

// ---- a brought-over session's choice ---------------------------------------------------

fn save_shell(se: &Sessions) {
    se.write_flags(|f| {
        f.set("proj", W, LIVE);
        f.set_launch("proj", W, Some(SavedLaunch::Shell));
    })
    .unwrap();
}

/// A choice for a lane already running is refused with today's text, and the lane is
/// released.
#[test]
fn moved_choose_refuses_a_running_lane() {
    let (_tmp, sb) = test_home();
    let (b, host) = on_transcripts(&sb);
    block_on(b.session_launch(P, W, false)).unwrap();
    let (se, _) = parts(&b);
    save_shell(&se);
    host.clear();
    let r = se.moved_choose(b.state(), P, W, MovedChoice::Shell);
    assert_eq!(r, Err(BackendError::Invalid(format!("@{W} already runs"))));
    assert!(!b.session_map().unwrap().pending("proj", W));
    assert!(host.attempts().is_empty(), "{:?}", host.attempts());
}

/// A choice made while a resume holds the lane is refused, and leaves the move as it was.
#[test]
fn moved_choose_refuses_while_a_resume_holds_the_lane() {
    let (_tmp, sb) = test_home();
    let (b, host) = resumable(&sb, &[W]);
    let (se, _) = parts(&b);
    save_shell(&se);
    let map = b.session_map().unwrap();
    let generation = se.generation();
    let resume = map
        .try_claim("proj", W, Holder::Resume { generation })
        .unwrap();
    let before = se.store.flags();
    let r = se.moved_choose(b.state(), P, W, MovedChoice::Shell);
    assert_eq!(
        unavailable(r),
        format!("{}: @{W} is being resumed", recovery::RECOVERING)
    );
    drop(resume);
    assert_eq!(se.store.flags(), before);
    assert_eq!(se.moved_result("proj", W), None);
    assert!(host.attempts().is_empty(), "{:?}", host.attempts());
    // With the lane free the same choice opens the shell.
    set_flags(&b, &[("proj", W, LIVE)]);
    se.moved_choose(b.state(), P, W, MovedChoice::Shell)
        .unwrap();
    assert!(map.get("proj", W).is_some());
    assert_eq!(se.store.flags().launch("proj", W), None);
}
