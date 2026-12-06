//! The panes of a backend's sessions: [`PaneSource`], the terminal source the Sessions
//! surface hands the terminal view. A lane's pane attaches to the pane the backend launched
//! for it, and never creates or closes one.
//!
//! The source reads the sessions through a [`BindingFeed`] (the live backend's session map,
//! or the Demo world's static map) and streams each pane through a [`StreamPort`] (the
//! home server's allowlisted port, or a canned one).
//!
//! A lane `"<registry key>/<worktree>"` maps to the feed's `(registry key, worktree)`.
//! Opening attaches to the session's binding at once when there is one; while a launch is
//! under way, or after the pane asked for a restart, it waits (up to [`ATTACH_WAIT`], on
//! the app's [`Timer`]) for a binding newer than the one it last attached to. A launch that
//! settles with no pane ends the wait at once; a restart that is refused, fails or never
//! binds in time drops its floor and attaches to the session that still runs. With no
//! session and none coming it fails, and the pane says to launch one.
//!
//! A pane hears every change of its lane's session ([`TerminalSource::session_changes`])
//! and opens again when a newer one runs ([`TerminalSource::wants_reopen`]): a launch from
//! the rail, a restart, or a daemon restart's resume, and a lane opened before any session
//! existed.
//!
//! The pane's output still comes only through its byte stream (the handle's target is the
//! port and the session's terminal), and `Ready` is queued up front: the stream holds input
//! until its first Snapshot, so nothing is typed early. Close, restart and eviction only
//! detach: the session's pane is the backend's to close.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

use futures::future::{select, Either};
use futures::stream::BoxStream;
use futures::StreamExt;
use keitora_term::stream::{PaneId, StreamPort};
use keitora_terminal::source::{
    ready, PaneEvent, PaneHandle, PaneSize, Pending, Readiness, SourceError, StreamTarget,
    TerminalSource,
};

use crate::timer::Timer;

/// How long an open waits for a launch or a restart to bind the session.
pub const ATTACH_WAIT: Duration = Duration::from_secs(15);

/// A session's pane, as a feed reports it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PaneBinding {
    /// The terminal the pane's byte stream is opened on.
    pub terminal_id: String,
    /// Which launch of the session it is: each new pane for the session counts up.
    pub generation: u64,
    /// The pane's working folder.
    pub cwd: PathBuf,
}

/// Where a [`PaneSource`] reads the sessions: the live backend's session map, or the
/// Demo world's static one.
pub trait BindingFeed: Send + Sync {
    /// The session of `worktree` in the project `key`, if one runs.
    fn binding(&self, key: &str, worktree: &str) -> Option<PaneBinding>;
    /// Whether a launch or restart of that session is under way.
    fn pending(&self, key: &str, worktree: &str) -> bool;
    /// Every change of a session (bound, unbound, pending or settled), as its
    /// `(key, worktree)`.
    fn changes(&self) -> BoxStream<'static, (String, String)>;
}

/// `"<registry key>/<worktree>"` as `(registry key, worktree)`; a worktree name holds no
/// `/`, so the last one splits them.
pub fn lane_key(lane: &str) -> Option<(&str, &str)> {
    lane.rsplit_once('/')
        .filter(|(key, wt)| !key.is_empty() && !wt.is_empty())
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

/// A lane with a pane, open or opening.
struct OpenLane {
    lane: String,
    /// Which open it is.
    ticket: u64,
    /// The generation it attached to; `None` while its open runs.
    gen: Option<u64>,
}

#[derive(Default)]
struct Lanes {
    /// Lanes with a pane, open or opening, least recently used first.
    open: Vec<OpenLane>,
    next_ticket: u64,
    /// The generation each lane last attached to.
    attached: HashMap<String, u64>,
    /// Lanes whose pane asked for a restart: the next open waits for a binding newer
    /// than this generation.
    restarting: HashMap<String, u64>,
    /// Each open pane's event sender (with its open's ticket), kept so its events stay
    /// open while it lives.
    events: HashMap<String, (u64, async_channel::Sender<PaneEvent>)>,
}

struct Shared {
    feed: Arc<dyn BindingFeed>,
    port: Arc<dyn StreamPort>,
    lanes: Mutex<Lanes>,
}

impl Shared {
    /// The handle for `lane` on `b`, if the open with `ticket` is still the lane's.
    fn attach(&self, lane: &str, ticket: u64, b: PaneBinding) -> Result<PaneHandle, SourceError> {
        let mut lanes = lock(&self.lanes);
        let Some(entry) = lanes
            .open
            .iter_mut()
            .find(|o| o.lane == lane && o.ticket == ticket)
        else {
            return Err(SourceError::Cancelled);
        };
        entry.gen = Some(b.generation);
        lanes.attached.insert(lane.to_string(), b.generation);
        lanes.restarting.remove(lane);
        let (tx, rx) = async_channel::bounded(4);
        // Queued up front: the stream holds input until its first Snapshot.
        let _ = tx.try_send(PaneEvent::Ready);
        lanes.events.insert(lane.to_string(), (ticket, tx));
        let target = StreamTarget {
            port: Arc::clone(&self.port),
            pane: PaneId(b.terminal_id),
        };
        Ok(PaneHandle::new(lane, rx, target, Readiness::Reported).with_cwd(b.cwd))
    }

    /// Drop the open with `ticket` (and only its own event sender).
    fn forget(&self, lane: &str, ticket: u64) {
        let mut lanes = lock(&self.lanes);
        lanes
            .open
            .retain(|o| !(o.lane == lane && o.ticket == ticket));
        if lanes.events.get(lane).is_some_and(|(t, _)| *t == ticket) {
            lanes.events.remove(lane);
        }
    }

    /// A restart's wait is over without a newer session: drop the floor and attach to
    /// the session that still runs, if one does.
    fn give_up(
        &self,
        lane: &str,
        ticket: u64,
        (key, wt): (&str, &str),
        why: &str,
    ) -> Result<PaneHandle, SourceError> {
        lock(&self.lanes).restarting.remove(lane);
        if let Some(b) = self.feed.binding(key, wt) {
            return self.attach(lane, ticket, b);
        }
        self.forget(lane, ticket);
        Err(SourceError::Create(why.to_string()))
    }
}

/// The panes of a backend's sessions: see the module doc.
pub struct PaneSource {
    shared: Arc<Shared>,
    timer: Arc<dyn Timer>,
    wait: Duration,
}

impl PaneSource {
    /// Panes over `feed`'s sessions, streamed through `port`; waits run on `timer` (the
    /// app's executor), each up to [`ATTACH_WAIT`].
    pub fn new(
        feed: Arc<dyn BindingFeed>,
        port: Arc<dyn StreamPort>,
        timer: Arc<dyn Timer>,
    ) -> PaneSource {
        PaneSource {
            shared: Arc::new(Shared {
                feed,
                port,
                lanes: Mutex::default(),
            }),
            timer,
            wait: ATTACH_WAIT,
        }
    }

    /// The same source, its waits each up to `wait`.
    pub fn with_wait(self, wait: Duration) -> PaneSource {
        PaneSource { wait, ..self }
    }

    /// The generation `lane`'s open pane attached to; `None` while it opens or has none.
    pub fn attached_gen(&self, lane: &str) -> Option<u64> {
        lock(&self.shared.lanes)
            .open
            .iter()
            .find(|o| o.lane == lane)
            .and_then(|o| o.gen)
    }

    /// Drop `lane`'s pane from the source; with `restart`, its next open waits for a
    /// newer session.
    fn detach(&self, lane: &str, restart: bool) {
        let mut lanes = lock(&self.shared.lanes);
        lanes.open.retain(|o| o.lane != lane);
        lanes.events.remove(lane);
        if restart {
            let floor = lanes.attached.get(lane).copied().unwrap_or(0);
            lanes.restarting.insert(lane.to_string(), floor);
        }
    }
}

impl TerminalSource for PaneSource {
    fn open(&self, lane: &str, _size: PaneSize) -> Pending<Result<PaneHandle, SourceError>> {
        let Some((key, wt)) = lane_key(lane) else {
            return ready(Err(SourceError::Create(format!("no session for {lane}"))));
        };
        let (key, wt) = (key.to_string(), wt.to_string());
        let (ticket, floor) = {
            let mut lanes = lock(&self.shared.lanes);
            if lanes.open.iter().any(|o| o.lane == lane) {
                return ready(Err(SourceError::AlreadyOpen(lane.into())));
            }
            lanes.next_ticket += 1;
            let ticket = lanes.next_ticket;
            lanes.open.push(OpenLane {
                lane: lane.to_string(),
                ticket,
                gen: None,
            });
            (ticket, lanes.restarting.get(lane).copied())
        };
        let newer = move |b: &PaneBinding| floor.is_none_or(|f| b.generation > f);
        let shared = Arc::clone(&self.shared);
        // Subscribed before the first look, so a bind in between is heard.
        let mut changes = shared.feed.changes();
        if let Some(b) = shared.feed.binding(&key, &wt).filter(&newer) {
            return ready(shared.attach(lane, ticket, b));
        }
        if floor.is_none() && !shared.feed.pending(&key, &wt) {
            shared.forget(lane, ticket);
            return ready(Err(SourceError::Create(format!(
                "no session runs in {wt}: launch it"
            ))));
        }
        let (lane, timer, wait) = (lane.to_string(), Arc::clone(&self.timer), self.wait);
        Box::pin(async move {
            let mut deadline = timer.after(wait);
            let mut heard = false;
            loop {
                if let Some(b) = shared.feed.binding(&key, &wt).filter(&newer) {
                    return shared.attach(&lane, ticket, b);
                }
                // The launch or restart settled without a newer session.
                if heard && !shared.feed.pending(&key, &wt) {
                    let why = format!("no session started in {wt}");
                    return match floor {
                        Some(_) => shared.give_up(&lane, ticket, (&key, &wt), &why),
                        None => {
                            shared.forget(&lane, ticket);
                            Err(SourceError::Create(why))
                        }
                    };
                }
                match select(changes.next(), deadline).await {
                    Either::Left((Some(k), rest)) => {
                        deadline = rest;
                        heard = k.0 == key && k.1 == wt;
                    }
                    Either::Left((None, _)) | Either::Right(_) => {
                        let why = format!("no session started in {wt} in time");
                        return match floor {
                            Some(_) => shared.give_up(&lane, ticket, (&key, &wt), &why),
                            None => {
                                shared.forget(&lane, ticket);
                                Err(SourceError::Create(why))
                            }
                        };
                    }
                }
            }
        })
    }

    fn touch(&self, lane: &str) {
        let mut lanes = lock(&self.shared.lanes);
        if let Some(i) = lanes.open.iter().position(|o| o.lane == lane) {
            let entry = lanes.open.remove(i);
            lanes.open.push(entry);
        }
    }

    /// Detach only: the session's pane runs on.
    fn close(&self, lane: &str) {
        self.detach(lane, false);
    }

    /// Detach, and attach the next open to the session the backend restarts.
    fn restart(&self, lane: &str) {
        self.detach(lane, true);
    }

    fn lanes(&self) -> Vec<String> {
        lock(&self.shared.lanes)
            .open
            .iter()
            .map(|o| o.lane.clone())
            .collect()
    }

    fn session_backed(&self) -> bool {
        true
    }

    fn session_changes(&self, lane: &str) -> Option<BoxStream<'static, ()>> {
        let (key, wt) = lane_key(lane)?;
        let want = (key.to_string(), wt.to_string());
        let changes = self.shared.feed.changes();
        Some(
            changes
                .filter(move |k| std::future::ready(*k == want))
                .map(|_| ())
                .boxed(),
        )
    }

    fn wants_reopen(&self, lane: &str) -> bool {
        let Some((key, wt)) = lane_key(lane) else {
            return false;
        };
        let Some(b) = self.shared.feed.binding(key, wt) else {
            return false;
        };
        let lanes = lock(&self.shared.lanes);
        match lanes.open.iter().find(|o| o.lane == lane) {
            // Its open runs, and takes the newest session.
            Some(OpenLane { gen: None, .. }) => false,
            Some(OpenLane { gen: Some(g), .. }) => b.generation > *g,
            None => b.generation > lanes.attached.get(lane).copied().unwrap_or(0),
        }
    }

    fn launch_pending(&self, lane: &str) -> bool {
        lane_key(lane).is_some_and(|(key, wt)| self.shared.feed.pending(key, wt))
    }
}

/// A feed over a fixed map the caller changes by hand: the Demo world's sessions, and the
/// tests'. Each bind of a session counts its generation up from 1, as the live map does.
#[derive(Default)]
pub struct StaticFeed {
    inner: Mutex<StaticInner>,
}

#[derive(Default)]
struct StaticInner {
    bindings: HashMap<(String, String), PaneBinding>,
    gens: HashMap<(String, String), u64>,
    pending: std::collections::HashSet<(String, String)>,
    subscribers: Vec<futures::channel::mpsc::UnboundedSender<(String, String)>>,
}

impl StaticInner {
    fn tell(&mut self, key: (String, String)) {
        self.subscribers
            .retain(|tx| tx.unbounded_send(key.clone()).is_ok());
    }
}

impl StaticFeed {
    pub fn new() -> StaticFeed {
        StaticFeed::default()
    }

    /// Bind `worktree` of `key` to `terminal_id` in `cwd`; its new generation.
    pub fn bind(&self, key: &str, worktree: &str, terminal_id: &str, cwd: PathBuf) -> u64 {
        let k = (key.to_string(), worktree.to_string());
        let mut inner = lock(&self.inner);
        let gen = inner.gens.entry(k.clone()).or_insert(0);
        *gen += 1;
        let generation = *gen;
        inner.bindings.insert(
            k.clone(),
            PaneBinding {
                terminal_id: terminal_id.to_string(),
                generation,
                cwd,
            },
        );
        inner.tell(k);
        generation
    }

    /// The session of `worktree` in `key` goes.
    pub fn unbind(&self, key: &str, worktree: &str) -> Option<PaneBinding> {
        let k = (key.to_string(), worktree.to_string());
        let mut inner = lock(&self.inner);
        let gone = inner.bindings.remove(&k);
        inner.tell(k);
        gone
    }

    /// A launch of that session is (or is no longer) under way.
    pub fn set_pending(&self, key: &str, worktree: &str, pending: bool) {
        let k = (key.to_string(), worktree.to_string());
        let mut inner = lock(&self.inner);
        if pending {
            inner.pending.insert(k.clone());
        } else {
            inner.pending.remove(&k);
        }
        inner.tell(k);
    }
}

impl BindingFeed for StaticFeed {
    fn binding(&self, key: &str, worktree: &str) -> Option<PaneBinding> {
        lock(&self.inner)
            .bindings
            .get(&(key.to_string(), worktree.to_string()))
            .cloned()
    }

    fn pending(&self, key: &str, worktree: &str) -> bool {
        lock(&self.inner)
            .pending
            .contains(&(key.to_string(), worktree.to_string()))
    }

    fn changes(&self) -> BoxStream<'static, (String, String)> {
        let (tx, rx) = futures::channel::mpsc::unbounded();
        lock(&self.inner).subscribers.push(tx);
        rx.boxed()
    }
}

/// The feed contract (feature `contract`): every [`BindingFeed`] drives a [`PaneSource`]
/// the same way. A feed's tests run [`contract::transcript`] over a [`contract::FeedRig`]
/// and compare it with [`contract::EXPECTED`].
#[cfg(any(test, feature = "contract"))]
pub mod contract {
    use super::*;
    use crate::timer::ManualTimer;
    use futures::executor::block_on;
    use keitora_term::stream::{Link, LinkError, Size};

    /// A feed under test, and the hands that change it, as its owner changes it.
    pub trait FeedRig {
        fn feed(&self) -> Arc<dyn BindingFeed>;
        /// Bind the session to `terminal_id`; its new generation.
        fn bind(&self, key: &str, worktree: &str, terminal_id: &str) -> u64;
        fn unbind(&self, key: &str, worktree: &str);
        fn set_pending(&self, key: &str, worktree: &str, pending: bool);
    }

    /// A port that opens nothing.
    struct NoPort;

    impl StreamPort for NoPort {
        fn open(&self, _: &PaneId, _: Size, _: u16) -> Result<Box<dyn Link>, LinkError> {
            Err(LinkError::NotFound)
        }
    }

    const LANE: &str = "proj/alpha";
    const SIZE: PaneSize = PaneSize { cols: 80, rows: 24 };

    fn opened(r: Result<PaneHandle, SourceError>) -> String {
        match r {
            Ok(h) => format!("attached {}", h.stream().pane.0),
            Err(e) => format!("refused {e}"),
        }
    }

    /// What a [`PaneSource`] over the rig's feed does through one scripted run.
    pub fn transcript(rig: &dyn FeedRig) -> Vec<String> {
        let timer = Arc::new(ManualTimer::new());
        let src = PaneSource::new(rig.feed(), Arc::new(NoPort), timer.clone());
        let mut out = Vec::new();
        out.push(opened(block_on(src.open(LANE, SIZE))));
        out.push(format!("gen {}", rig.bind("proj", "alpha", "t1")));
        out.push(format!("reopen {}", src.wants_reopen(LANE)));
        out.push(opened(block_on(src.open(LANE, SIZE))));
        out.push(format!("attached gen {:?}", src.attached_gen(LANE)));
        out.push(format!("reopen {}", src.wants_reopen(LANE)));
        out.push(format!("gen {}", rig.bind("proj", "alpha", "t2")));
        out.push(format!("reopen {}", src.wants_reopen(LANE)));
        src.close(LANE);
        out.push(opened(block_on(src.open(LANE, SIZE))));
        out.push(format!("attached gen {:?}", src.attached_gen(LANE)));
        // A restart with nothing pending waits, and falls back to the running session.
        src.restart(LANE);
        let open = src.open(LANE, SIZE);
        let waiter = std::thread::spawn(move || block_on(open));
        for _ in 0..500 {
            if timer.pending() > 0 {
                break;
            }
            std::thread::sleep(Duration::from_millis(2));
        }
        timer.advance(ATTACH_WAIT);
        out.push(opened(waiter.join().unwrap()));
        // Gone, and nothing pending: the open fails at once.
        src.close(LANE);
        rig.unbind("proj", "alpha");
        out.push(opened(block_on(src.open(LANE, SIZE))));
        rig.set_pending("proj", "alpha", true);
        rig.set_pending("proj", "alpha", false);
        out.push(format!("lanes {:?}", src.lanes()));
        out
    }

    /// What every feed's [`transcript`] reads.
    pub const EXPECTED: [&str; 13] = [
        "refused create failed: no session runs in alpha: launch it",
        "gen 1",
        "reopen true",
        "attached t1",
        "attached gen Some(1)",
        "reopen false",
        "gen 2",
        "reopen true",
        "attached t2",
        "attached gen Some(2)",
        "attached t2",
        "refused create failed: no session runs in alpha: launch it",
        "lanes []",
    ];

    /// A [`StaticFeed`] as a rig.
    #[derive(Default)]
    pub struct StaticRig(pub Arc<StaticFeed>);

    impl FeedRig for StaticRig {
        fn feed(&self) -> Arc<dyn BindingFeed> {
            self.0.clone()
        }
        fn bind(&self, key: &str, worktree: &str, terminal_id: &str) -> u64 {
            self.0
                .bind(key, worktree, terminal_id, PathBuf::from("proj"))
        }
        fn unbind(&self, key: &str, worktree: &str) {
            self.0.unbind(key, worktree);
        }
        fn set_pending(&self, key: &str, worktree: &str, pending: bool) {
            self.0.set_pending(key, worktree, pending);
        }
    }
}

#[cfg(test)]
#[path = "pane_source_tests.rs"]
mod tests;
