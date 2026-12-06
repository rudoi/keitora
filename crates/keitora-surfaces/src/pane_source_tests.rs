use super::*;
use crate::timer::ManualTimer;
use futures::executor::block_on;
use keitora_term::stream::{Link, LinkError, Size};

/// A port that records the panes asked for and opens nothing.
#[derive(Default)]
struct Port(Mutex<Vec<String>>);

impl StreamPort for Port {
    fn open(&self, pane: &PaneId, _: Size, _: u16) -> Result<Box<dyn Link>, LinkError> {
        lock(&self.0).push(pane.0.clone());
        Err(LinkError::NotFound)
    }
}

const LANE: &str = "proj/alpha";
const SIZE: PaneSize = PaneSize { cols: 80, rows: 24 };

fn source() -> (Arc<StaticFeed>, PaneSource, Arc<ManualTimer>) {
    let feed = Arc::new(StaticFeed::new());
    let timer = Arc::new(ManualTimer::new());
    let src = PaneSource::new(feed.clone(), Arc::new(Port::default()), timer.clone());
    (feed, src, timer)
}

fn bind(feed: &StaticFeed, n: u32) -> u64 {
    feed.bind(
        "proj",
        "alpha",
        &format!("t{n}"),
        PathBuf::from(r"D:\scratch\sb\repos\alpha"),
    )
}

/// Run `open` on another thread, so the test can change the feed meanwhile.
fn spawn_open(
    open: Pending<Result<PaneHandle, SourceError>>,
) -> std::thread::JoinHandle<Result<PaneHandle, SourceError>> {
    std::thread::spawn(move || block_on(open))
}

/// Wait (bounded) for the timer to have a waiter: the open is in its wait.
fn waiting(timer: &ManualTimer) {
    for _ in 0..500 {
        if timer.pending() > 0 {
            return;
        }
        std::thread::sleep(Duration::from_millis(2));
    }
    panic!("the open never waited");
}

#[test]
fn a_lane_names_its_registry_key_and_worktree() {
    assert_eq!(lane_key("proj/alpha"), Some(("proj", "alpha")));
    assert_eq!(lane_key("group/proj/alpha"), Some(("group/proj", "alpha")));
    assert_eq!(lane_key("alpha"), None);
    assert_eq!(lane_key("proj/"), None);
}

#[test]
fn an_open_attaches_to_the_bound_terminal_with_ready_queued() {
    let (feed, src, _timer) = source();
    bind(&feed, 7);
    let h = block_on(src.open(LANE, SIZE)).unwrap();
    assert_eq!(h.stream().pane, PaneId("t7".into()));
    assert_eq!(h.readiness(), Readiness::Reported);
    assert_eq!(h.events().try_recv(), Ok(PaneEvent::Ready));
    assert_eq!(
        h.cwd(),
        Some(std::path::Path::new(r"D:\scratch\sb\repos\alpha"))
    );
    assert_eq!(src.lanes(), [LANE]);
    assert_eq!(src.attached_gen(LANE), Some(1));
    assert!(src.session_backed());
    // The handle's port is the one the source was given.
    let _ = h.stream().port.open(&h.stream().pane, SIZE, 0);
    // A second open of an open lane is refused.
    assert!(matches!(
        block_on(src.open(LANE, SIZE)),
        Err(SourceError::AlreadyOpen(_))
    ));
}

#[test]
fn with_no_session_and_none_coming_the_open_fails_at_once() {
    let (_feed, src, _timer) = source();
    let err = block_on(src.open(LANE, SIZE)).unwrap_err();
    assert!(err.to_string().contains("launch it"), "{err}");
    assert!(src.lanes().is_empty());
    assert!(matches!(
        block_on(src.open("bare", SIZE)),
        Err(SourceError::Create(_))
    ));
}

#[test]
fn a_pending_launch_is_awaited() {
    let (feed, src, timer) = source();
    feed.set_pending("proj", "alpha", true);
    let open = spawn_open(src.open(LANE, SIZE));
    waiting(&timer);
    bind(&feed, 3);
    let h = open.join().unwrap().unwrap();
    assert_eq!(h.stream().pane, PaneId("t3".into()));
}

/// A launch under way that never binds: the open waits its whole wait (and no longer),
/// then fails, and the lane is free for the next open.
#[test]
fn attach_waits_for_a_binding_then_times_out() {
    let (feed, src, timer) = source();
    let src = src.with_wait(Duration::from_secs(3));
    feed.set_pending("proj", "alpha", true);
    let open = spawn_open(src.open(LANE, SIZE));
    waiting(&timer);
    timer.advance(Duration::from_secs(2));
    assert_eq!(timer.pending(), 1, "still waiting before its wait is up");
    timer.advance(Duration::from_secs(1));
    let err = open.join().unwrap().unwrap_err();
    assert!(err.to_string().contains("in time"), "{err}");
    assert_eq!(timer.now(), Duration::from_secs(3));
    assert!(src.lanes().is_empty());
    // Bound since: the next open attaches at once.
    bind(&feed, 1);
    assert_eq!(
        block_on(src.open(LANE, SIZE)).unwrap().stream().pane,
        PaneId("t1".into())
    );
}

#[test]
fn a_launch_that_settles_with_no_session_fails_the_open_at_once() {
    let (feed, src, timer) = source();
    feed.set_pending("proj", "alpha", true);
    let open = spawn_open(src.open(LANE, SIZE));
    waiting(&timer);
    // Another lane's change is not this one's.
    feed.bind("proj", "bravo", "t9", PathBuf::from(r"D:\scratch\sb"));
    feed.set_pending("proj", "alpha", false);
    let err = open.join().unwrap().unwrap_err();
    assert!(err.to_string().contains("no session started"), "{err}");
    assert!(src.lanes().is_empty());
    assert_eq!(timer.now(), Duration::ZERO, "no wait ran out");
}

#[test]
fn a_restart_waits_for_a_newer_session_and_close_only_detaches() {
    let (feed, src, timer) = source();
    bind(&feed, 1);
    let first = block_on(src.open(LANE, SIZE)).unwrap();
    assert_eq!(first.stream().pane, PaneId("t1".into()));
    // A close detaches: the same session attaches again.
    src.close(LANE);
    assert!(src.lanes().is_empty());
    let again = block_on(src.open(LANE, SIZE)).unwrap();
    assert_eq!(again.stream().pane, PaneId("t1".into()));
    // A restart waits past the session it had, for the backend's new one.
    src.restart(LANE);
    let open = spawn_open(src.open(LANE, SIZE));
    waiting(&timer);
    assert_eq!(src.attached_gen(LANE), None, "opening");
    feed.set_pending("proj", "alpha", true);
    feed.unbind("proj", "alpha");
    bind(&feed, 2);
    feed.set_pending("proj", "alpha", false);
    let h = open.join().unwrap().unwrap();
    assert_eq!(h.stream().pane, PaneId("t2".into()));
    assert_eq!(src.attached_gen(LANE), Some(2));
}

#[test]
fn a_refused_restart_attaches_again_to_the_session_that_still_runs() {
    let (feed, src, timer) = source();
    bind(&feed, 1);
    drop(block_on(src.open(LANE, SIZE)).unwrap());
    src.restart(LANE);
    let open = spawn_open(src.open(LANE, SIZE));
    waiting(&timer);
    // The backend refused before it began: it tells the feed, with no pending launch.
    feed.set_pending("proj", "alpha", true);
    feed.set_pending("proj", "alpha", false);
    let h = open.join().unwrap().unwrap();
    assert_eq!(h.stream().pane, PaneId("t1".into()));
    assert_eq!(timer.now(), Duration::ZERO, "at once, not after the wait");
    // The floor is gone: a close and an open attach at once.
    src.close(LANE);
    assert!(block_on(src.open(LANE, SIZE)).is_ok());
}

#[test]
fn a_restart_that_never_binds_falls_back_to_the_running_session_in_time() {
    let (feed, src, timer) = source();
    bind(&feed, 1);
    drop(block_on(src.open(LANE, SIZE)).unwrap());
    src.restart(LANE);
    let open = spawn_open(src.open(LANE, SIZE));
    waiting(&timer);
    timer.advance(ATTACH_WAIT);
    let h = open.join().unwrap().unwrap();
    assert_eq!(h.stream().pane, PaneId("t1".into()));
    assert_eq!(src.lanes(), [LANE]);
    // With no session left at all, the timed-out restart fails and clears its floor.
    src.restart(LANE);
    feed.unbind("proj", "alpha");
    let open = spawn_open(src.open(LANE, SIZE));
    waiting(&timer);
    timer.advance(ATTACH_WAIT);
    let err = open.join().unwrap().unwrap_err();
    assert!(err.to_string().contains("in time"), "{err}");
    assert!(src.lanes().is_empty());
    bind(&feed, 4);
    assert_eq!(
        block_on(src.open(LANE, SIZE)).unwrap().stream().pane,
        PaneId("t4".into())
    );
}

#[test]
fn a_close_while_waiting_cancels_the_open() {
    let (feed, src, timer) = source();
    feed.set_pending("proj", "alpha", true);
    let open = spawn_open(src.open(LANE, SIZE));
    waiting(&timer);
    src.close(LANE);
    bind(&feed, 1);
    assert_eq!(open.join().unwrap().unwrap_err(), SourceError::Cancelled);
}

#[test]
fn an_old_open_giving_up_forgets_only_its_own_events() {
    let (feed, src, _timer) = source();
    bind(&feed, 1);
    let h = block_on(src.open(LANE, SIZE)).unwrap();
    // An older open of the lane (another ticket) giving up leaves this one alone.
    src.shared.forget(LANE, 99);
    assert_eq!(src.lanes(), [LANE]);
    assert_eq!(h.events().try_recv(), Ok(PaneEvent::Ready));
    assert!(!h.events().is_closed());
    // Its own does drop it.
    src.shared.forget(LANE, 1);
    assert!(src.lanes().is_empty());
    assert!(h.events().is_closed());
}

/// A newer generation of the lane's session (a launch from the rail, a restart, a daemon
/// restart's resume) asks the pane to open again, and the open takes it.
#[test]
fn attach_follows_a_new_generation() {
    let (feed, src, _timer) = source();
    let mut changes = src.session_changes(LANE).unwrap();
    assert!(src.session_changes("bare").is_none());
    // Nothing runs: nothing to open.
    assert!(!src.wants_reopen(LANE));
    // A lane that failed before any session ran attaches once one is launched.
    assert!(block_on(src.open(LANE, SIZE)).is_err());
    bind(&feed, 1);
    assert_eq!(block_on(changes.next()), Some(()));
    assert!(src.wants_reopen(LANE));
    let _h = block_on(src.open(LANE, SIZE)).unwrap();
    assert!(!src.wants_reopen(LANE), "attached to the newest");
    // Another lane's session is not this one's change.
    feed.bind("proj", "bravo", "t9", PathBuf::new());
    bind(&feed, 2);
    assert_eq!(block_on(changes.next()), Some(()));
    assert!(src.wants_reopen(LANE));
    // Reopened, it attaches to the new generation.
    src.close(LANE);
    let h2 = block_on(src.open(LANE, SIZE)).unwrap();
    assert_eq!(h2.stream().pane, PaneId("t2".into()));
    assert_eq!(src.attached_gen(LANE), Some(2));
    // While its open runs, the open takes the newest.
    src.restart(LANE);
    let opening = src.open(LANE, SIZE);
    bind(&feed, 3);
    assert!(!src.wants_reopen(LANE));
    drop(opening);
}

#[test]
fn launch_pending_follows_the_feed() {
    let (feed, src, _timer) = source();
    assert!(!src.launch_pending(LANE));
    feed.set_pending("proj", "alpha", true);
    assert!(src.launch_pending(LANE));
    feed.set_pending("proj", "alpha", false);
    assert!(!src.launch_pending(LANE));
    feed.set_pending("bare", "", true);
    assert!(!src.launch_pending("bare"), "a lane without a worktree");
}

/// A pane attached to a launch that is pending, whose pane is replaced by the fallback's:
/// its restarted open waits, then attaches to the newer binding.
#[test]
fn a_restarted_open_attaches_to_the_fallbacks_pane() {
    let (feed, src, timer) = source();
    bind(&feed, 1);
    drop(block_on(src.open(LANE, SIZE)).unwrap());
    feed.set_pending("proj", "alpha", true);
    src.restart(LANE);
    let open = spawn_open(src.open(LANE, SIZE));
    waiting(&timer);
    feed.unbind("proj", "alpha");
    bind(&feed, 2);
    let h = open.join().unwrap().unwrap();
    assert_eq!(h.stream().pane, PaneId("t2".into()));
    assert_eq!(src.attached_gen(LANE), Some(2));
}

/// The same, but the launch settles with nothing bound: the open fails.
#[test]
fn a_restarted_open_fails_when_the_launch_gives_up() {
    let (feed, src, timer) = source();
    bind(&feed, 1);
    drop(block_on(src.open(LANE, SIZE)).unwrap());
    feed.set_pending("proj", "alpha", true);
    src.restart(LANE);
    let open = spawn_open(src.open(LANE, SIZE));
    waiting(&timer);
    feed.unbind("proj", "alpha");
    feed.set_pending("proj", "alpha", false);
    let err = open.join().unwrap().unwrap_err();
    assert_eq!(
        err.to_string(),
        "create failed: no session started in alpha"
    );
    assert!(src.lanes().is_empty());
}

#[test]
fn the_static_feed_keeps_the_feed_contract() {
    let rig = contract::StaticRig::default();
    assert_eq!(contract::transcript(&rig), contract::EXPECTED);
}
