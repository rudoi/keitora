//! The shared pane poller: one list per tick for every waiter, numbered and
//! generation-stamped snapshots, a thread that runs only while someone waits, and the
//! fake host's per-lane controls under two launches at once.

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::channel;
use std::sync::{Arc, Barrier, Mutex};
use std::time::{Duration, Instant};

use keitora_core::locks::lock;

use super::fake::FakeHost;
use super::host::{HostPane, SessionHost};
use super::pane_io::{
    wait_seen, watch_window, Listed, PanePoller, Seen, Watch, SEEN_CAP, SEEN_POLL,
};
use crate::test_util::eventually;

/// Long enough for any tick on a loaded machine; a wait this long only ends on a snapshot.
const FAR: Duration = Duration::from_secs(20);

fn far() -> Instant {
    Instant::now() + FAR
}

/// A started fake host with `n` plain panes, in a scratch folder.
fn host_with_panes(n: usize) -> (tempfile::TempDir, Arc<FakeHost>, Vec<HostPane>) {
    let tmp = tempfile::TempDir::new().unwrap();
    let host = Arc::new(FakeHost::default());
    host.start().unwrap();
    let panes = (0..n)
        .map(|_| host.create(tmp.path(), &[], None).unwrap())
        .collect();
    (tmp, host, panes)
}

fn lists(host: &FakeHost) -> usize {
    host.calls().iter().filter(|c| *c == "list").count()
}

/// Hold the next pane list read inside the host, after it read its panes: the test hears
/// when it got there and lets it answer.
fn hold_next_list(host: &FakeHost) -> (std::sync::mpsc::Receiver<()>, std::sync::mpsc::Sender<()>) {
    let (at_tx, at) = channel();
    let (go, go_rx) = channel::<()>();
    let go_rx = Mutex::new(go_rx);
    *lock(&host.in_list) = Some(Box::new(move || {
        let _ = at_tx.send(());
        let _ = lock(&go_rx).recv();
    }));
    (at, go)
}

/// Lanes waiting at once share each tick: `ROUNDS` rounds of `LANES` waiters cost exactly
/// one list read per round.
#[test]
fn waiting_lanes_cause_one_list_per_tick() {
    const LANES: usize = 6;
    const ROUNDS: usize = 4;
    let (_tmp, host, panes) = host_with_panes(LANES);
    let poller = PanePoller::new(host.clone(), Arc::default());
    host.clear();
    let barrier = Arc::new(Barrier::new(LANES));
    let threads: Vec<_> = panes
        .iter()
        .map(|pane| {
            let mut waiter = poller.watch(&pane.pane_id);
            let barrier = barrier.clone();
            std::thread::spawn(move || {
                for _ in 0..ROUNDS {
                    barrier.wait();
                    assert_eq!(waiter.next(far()), Listed::Present);
                    barrier.wait();
                }
            })
        })
        .collect();
    for t in threads {
        t.join().unwrap();
    }
    assert_eq!(lists(&host), ROUNDS, "{:?}", host.calls());
}

/// A list read that began before a pane's create returned (its answer read before the pane
/// existed) never calls the pane gone: the pane's waiter, registered after the create, skips
/// it and takes the next tick. A waiter registered before it does take that read.
#[test]
fn a_list_begun_before_the_create_returned_never_makes_the_new_pane_gone() {
    let (tmp, host, panes) = host_with_panes(1);
    let poller = PanePoller::new(host.clone(), Arc::default());
    // The id the next create gives, waited on from before the create.
    let mut early = poller.watch("p2");
    let (at, go) = hold_next_list(&host);
    let mut other = poller.watch(&panes[0].pane_id);
    let first = std::thread::spawn(move || other.next(far()));
    at.recv_timeout(FAR)
        .expect("the first tick never read its list");
    // The read is in flight, its answer taken: the pane is made now.
    let pane = host.create(tmp.path(), &[], None).unwrap();
    assert_eq!(pane.pane_id, "p2");
    let mut waiter = poller.watch(&pane.pane_id);
    go.send(()).unwrap();
    assert_eq!(first.join().unwrap(), Listed::Present);
    assert_eq!(
        early.next(far()),
        Listed::Gone,
        "the in-flight read lacked it"
    );
    assert_eq!(waiter.next(far()), Listed::Present);
    assert_eq!(lists(&host), 2, "{:?}", host.calls());
}

/// A list it will accept already being read is waited for past the waiter's deadline, as a
/// launch once waited for its own list; a held list holds the launch.
#[test]
fn a_tick_in_flight_is_waited_for_past_the_deadline() {
    let (_tmp, host, panes) = host_with_panes(1);
    let poller = PanePoller::new(host.clone(), Arc::default());
    let (at, go) = hold_next_list(&host);
    let mut waiter = poller.watch(&panes[0].pane_id);
    let waiting = std::thread::spawn(move || waiter.next(Instant::now() + SEEN_POLL));
    at.recv_timeout(FAR).expect("the tick never read its list");
    std::thread::sleep(SEEN_POLL * 3);
    assert!(!waiting.is_finished(), "gave up on a list being read");
    go.send(()).unwrap();
    assert_eq!(waiting.join().unwrap(), Listed::Present);
}

/// A snapshot stamped with another generation than the waiter's is skipped; the next one
/// of its own is taken.
#[test]
fn a_snapshot_of_another_generation_is_ignored() {
    let (_tmp, host, panes) = host_with_panes(1);
    let generation = Arc::new(AtomicU64::new(6));
    let poller = PanePoller::new(host.clone(), generation.clone());
    let mut waiter = poller.watch(&panes[0].pane_id);
    // The server generation goes back to an older one before the first tick: no tick it
    // accepts can come, so it wants none and answers unknown within a poll.
    generation.store(5, Ordering::SeqCst);
    host.clear();
    let asked = Instant::now();
    assert_eq!(waiter.next(far()), Listed::Unknown);
    assert!(asked.elapsed() < FAR / 4, "{:?}", asked.elapsed());
    assert_eq!(lists(&host), 0, "no tick for it: {:?}", host.calls());
    generation.store(6, Ordering::SeqCst);
    assert_eq!(waiter.next(far()), Listed::Present);
    // A waiter of the generation now current takes the ticks the old one can't.
    generation.store(7, Ordering::SeqCst);
    let mut newer = poller.watch(&panes[0].pane_id);
    assert_eq!(newer.next(far()), Listed::Present);
    let short = Instant::now() + SEEN_POLL * 3;
    assert_eq!(waiter.next(short), Listed::Unknown);
}

/// A launch waiting on its pane when the server generation moves stops at once: its waiter
/// gives up on a tick of its own generation within about a poll, so a seen wait and an
/// early-exit watch look at `still()` again rather than sleeping out the seen cap.
#[test]
fn a_moved_generation_stops_a_seen_wait_and_a_watch_within_a_poll() {
    let (_tmp, host, panes) = host_with_panes(1);
    let generation = Arc::new(AtomicU64::new(3));
    let poller = PanePoller::new(host.clone(), generation.clone());
    let pane = panes[0].clone();
    let still = {
        let generation = generation.clone();
        move || generation.load(Ordering::SeqCst) == 3
    };
    // The pane runs only its shell: the seen wait keeps looking until its cap.
    let mut waiter = poller.watch(&pane.pane_id);
    let exe = std::path::Path::new("agent.exe");
    let bump = |generation: Arc<AtomicU64>| {
        std::thread::spawn(move || {
            std::thread::sleep(SEEN_POLL * 3);
            generation.fetch_add(1, Ordering::SeqCst);
        })
    };
    let bumped = bump(generation.clone());
    let started = Instant::now();
    let seen = wait_seen(
        host.rules().flavor(),
        &*host,
        Some(&mut waiter),
        &pane,
        exe,
        SEEN_CAP,
        &still,
    );
    bumped.join().unwrap();
    assert_eq!(seen, Seen::Stopped);
    assert!(started.elapsed() < SEEN_CAP / 2, "{:?}", started.elapsed());
    // The same for an early-exit watch, whose first look waits up to the seen cap.
    generation.store(3, Ordering::SeqCst);
    let mut waiter = poller.watch(&pane.pane_id);
    let bumped = bump(generation.clone());
    let started = Instant::now();
    let watched = watch_window(&mut waiter, SEEN_CAP, &still);
    bumped.join().unwrap();
    assert_eq!(watched, Watch::Stopped);
    assert!(started.elapsed() < SEEN_CAP / 2, "{:?}", started.elapsed());
}

/// A list that can't be read is unknown to every waiter at once, and every watch goes on
/// to the end of its window.
#[test]
fn an_unreadable_list_keeps_every_watch_going() {
    const LANES: usize = 4;
    let (_tmp, host, panes) = host_with_panes(LANES);
    let poller = PanePoller::new(host.clone(), Arc::default());
    host.fail_list.store(true, Ordering::SeqCst);
    host.clear();
    let barrier = Arc::new(Barrier::new(LANES));
    let window = SEEN_POLL * 3;
    let threads: Vec<_> = panes
        .iter()
        .map(|pane| {
            let mut waiter = poller.watch(&pane.pane_id);
            let barrier = barrier.clone();
            std::thread::spawn(move || {
                barrier.wait();
                let first = waiter.next(far());
                barrier.wait();
                let started = Instant::now();
                let watched = watch_window(&mut waiter, window, &|| true);
                (first, watched, started.elapsed())
            })
        })
        .collect();
    for t in threads {
        let (first, watched, took) = t.join().unwrap();
        assert_eq!(first, Listed::Unknown);
        assert_eq!(watched, Watch::Stayed);
        assert!(took >= window, "{took:?}");
    }
}

/// The thread stops once no waiter is left, and the next watch starts it again.
#[test]
fn the_thread_stops_when_nothing_waits_and_starts_again() {
    let (_tmp, host, panes) = host_with_panes(1);
    let poller = PanePoller::new(host.clone(), Arc::default());
    assert!(!poller.running());
    let mut waiter = poller.watch(&panes[0].pane_id);
    assert!(poller.running());
    assert_eq!(waiter.next(far()), Listed::Present);
    drop(waiter);
    assert!(eventually(FAR, Duration::from_millis(5), || !poller.running()));
    host.clear();
    let mut again = poller.watch(&panes[0].pane_id);
    assert!(poller.running());
    assert_eq!(again.next(far()), Listed::Present);
    assert_eq!(lists(&host), 1, "{:?}", host.calls());
    // Registered, never asking: no list is read for it.
    let quiet = poller.watch(&panes[0].pane_id);
    drop(again);
    std::thread::sleep(SEEN_POLL * 3);
    assert_eq!(lists(&host), 1, "{:?}", host.calls());
    drop(quiet);
    assert!(eventually(FAR, Duration::from_millis(5), || !poller.running()));
}

/// A waiter dropped while another waits (one that timed out mid-tick, one that never
/// asked) stalls nobody: the other gets the tick in flight and the next.
#[test]
fn dropping_a_waiter_mid_wait_does_not_stall_the_others() {
    let (_tmp, host, panes) = host_with_panes(2);
    let poller = PanePoller::new(host.clone(), Arc::default());
    let (at, go) = hold_next_list(&host);
    let mut staying = poller.watch(&panes[0].pane_id);
    let waiting = std::thread::spawn(move || {
        let first = staying.next(far());
        let second = staying.next(far());
        (first, second)
    });
    at.recv_timeout(FAR).expect("the tick never read its list");
    // One gives up while the tick is in flight; another never asks.
    let mut leaving = poller.watch(&panes[1].pane_id);
    assert_eq!(
        leaving.next(Instant::now() + SEEN_POLL),
        Listed::Timeout,
        "the in-flight tick began before it"
    );
    drop(leaving);
    drop(poller.watch(&panes[1].pane_id));
    go.send(()).unwrap();
    assert_eq!(waiting.join().unwrap(), (Listed::Present, Listed::Present));
}

// ---- two lanes at once on the fake host's per-lane controls ----------------------------

mod lanes {
    use super::super::tests::{
        flags, lane_folder, outcome, resumable, resume_on_thread, test_home, P, POLL, W, WAIT,
    };
    use super::super::ResumeOutcomeKind;
    use crate::test_util::eventually;

    /// The second lane: the project's own main worktree.
    const W2: &str = "proj";

    /// Two resumes held at their creates at once, each by its own lane's hold: a terminate
    /// of one cancels only it, and the other, released first, resumes while the first is
    /// still held.
    #[test]
    fn two_lanes_are_held_independently() {
        let (_tmp, sb) = test_home();
        let (b, host) = resumable(&sb, &[W, W2]);
        let (d1, d2) = (lane_folder(&b, "proj", W), lane_folder(&b, "proj", W2));
        assert_ne!(d1, d2);
        let (r1, r2) = (host.hold_create_in(&d1), host.hold_create_in(&d2));
        let first = resume_on_thread(&b, W);
        let second = resume_on_thread(&b, W2);
        assert!(eventually(WAIT, POLL, || !host.create_hold_waits_in(&d1)
            && !host.create_hold_waits_in(&d2)));
        let map = b.session_map().unwrap();
        assert!(map.pending("proj", W) && map.pending("proj", W2));
        let (se, st) = (b.sessions_for_test().unwrap(), b.state());
        se.terminate(st, P, W).unwrap();
        r2.send(()).unwrap();
        assert_eq!(
            outcome(second.join().unwrap()).0,
            ResumeOutcomeKind::Resumed
        );
        assert!(map.pending("proj", W), "the first is still held");
        r1.send(()).unwrap();
        assert_eq!(
            outcome(first.join().unwrap()).0,
            ResumeOutcomeKind::Cancelled
        );
        assert!(map.get_raw("proj", W).is_none());
        assert!(map.get("proj", W2).is_some());
        let f = flags(&sb);
        assert!(f.get("proj", W).terminated && !f.get("proj", W).live);
        assert!(f.get("proj", W2).live);
    }

    /// Two resumes watched at once over the one poller, each lane with its own exit: the
    /// lane set to exit within its window falls back to a continue, the other resumes.
    #[test]
    fn two_lanes_exit_independently_while_watched_at_once() {
        let (_tmp, sb) = test_home();
        let (b, host) = resumable(&sb, &[W, W2]);
        let d1 = lane_folder(&b, "proj", W);
        // Seen at its first fresh read, gone at its next.
        host.exit_after_lists_in(&d1, [1]);
        let first = resume_on_thread(&b, W);
        let second = resume_on_thread(&b, W2);
        assert_eq!(
            outcome(first.join().unwrap()).0,
            ResumeOutcomeKind::Continued
        );
        assert_eq!(
            outcome(second.join().unwrap()).0,
            ResumeOutcomeKind::Resumed
        );
        let map = b.session_map().unwrap();
        assert!(map.get("proj", W).is_some() && map.get("proj", W2).is_some());
    }
}
