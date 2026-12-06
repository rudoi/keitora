//! ScratchSource logic over a fake herdr: no process is ever spawned and no
//! live server is touched. The runner answers by call shape and logs every
//! argv; the stream ports are in-memory ones that log every open into the same
//! log, so the order of the two is checkable.

use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

use futures::executor::block_on;
use keitora_term::stream::MemServer;

use super::*;
use crate::server::herdr::{HerdrError, RawOutput, Runner};
use crate::server::scratch::{scratch_root, LedgerEntry, ProcessQuery};
use crate::test_util::wait_until;

const UP: &str = r#"{"running":true,"version":"0.9.5","protocol":22,"socket":"s"}"#;

/// The fake server: answers each allowed call by its shape.
#[derive(Default)]
struct Herd {
    log: Arc<Mutex<Vec<String>>>,
    creates: AtomicU32,
    in_flight: AtomicU32,
    max_in_flight: AtomicU32,
    /// While held, each create waits for a permit.
    hold: Mutex<(bool, u32)>,
    released: Condvar,
    fail_creates: Mutex<HashSet<u32>>,
    listing: Mutex<String>,
}

impl Herd {
    fn new(log: &Arc<Mutex<Vec<String>>>) -> Arc<Self> {
        Arc::new(Self {
            log: log.clone(),
            listing: Mutex::new(r#"{"result":{"panes":[]}}"#.into()),
            ..Default::default()
        })
    }

    fn hold(&self) {
        self.hold.lock().unwrap().0 = true;
    }

    fn release(&self, permits: u32) {
        self.hold.lock().unwrap().1 += permits;
        self.released.notify_all();
    }

    fn unhold(&self) {
        self.hold.lock().unwrap().0 = false;
        self.released.notify_all();
    }

    fn json(body: &str) -> Result<RawOutput, HerdrError> {
        Ok(RawOutput {
            success: true,
            code: Some(0),
            stdout: body.into(),
            stderr: String::new(),
        })
    }

    fn create(&self) -> Result<RawOutput, HerdrError> {
        let k = self.creates.fetch_add(1, Ordering::SeqCst) + 1;
        let now = self.in_flight.fetch_add(1, Ordering::SeqCst) + 1;
        self.max_in_flight.fetch_max(now, Ordering::SeqCst);
        {
            let mut h = self.hold.lock().unwrap();
            while h.0 && h.1 == 0 {
                h = self.released.wait(h).unwrap();
            }
            if h.0 {
                h.1 -= 1;
            }
        }
        self.in_flight.fetch_sub(1, Ordering::SeqCst);
        if self.fail_creates.lock().unwrap().contains(&k) {
            return Err(HerdrError::Spawn("create failed".into()));
        }
        Self::json(&format!(
            r#"{{"result":{{"root_pane":{{"workspace_id":"w{k}","pane_id":"w{k}:p1","terminal_id":"term_{k}"}}}}}}"#
        ))
    }
}

impl Runner for Herd {
    fn run(&self, args: &[String], _deadline: Duration) -> Result<RawOutput, HerdrError> {
        let words: Vec<&str> = args.iter().map(String::as_str).collect();
        // The cwd is a temp path; the log keeps the call's shape.
        let entry = match words[..] {
            ["workspace", "create", ..] => "workspace create".to_string(),
            _ => args.join(" "),
        };
        self.log.lock().unwrap().push(entry);
        match words[..] {
            ["status", "server", "--json"] => Self::json(UP),
            ["workspace", "create", ..] => self.create(),
            ["pane", "list"] => Self::json(&self.listing.lock().unwrap()),
            ["pane", "close", _] => Self::json(r#"{"result":{}}"#),
            _ => Err(HerdrError::Spawn("unscripted".into())),
        }
    }
}

/// An in-memory stream port that logs each open (`stream open <id> <cols>x<rows>`).
struct LogPort {
    log: Arc<Mutex<Vec<String>>>,
    server: MemServer,
}

impl StreamPort for LogPort {
    fn open(
        &self,
        pane: &PaneId,
        size: Size,
        history_rows: u16,
    ) -> Result<Box<dyn Link>, LinkError> {
        self.log.lock().unwrap().push(format!(
            "stream open {} {}x{}",
            pane.0, size.cols, size.rows
        ));
        self.server.port().open(pane, size, history_rows)
    }
}

/// The fake ports: the log's port for any server status, or none at all.
struct FakePorts {
    log: Arc<Mutex<Vec<String>>>,
    fail: AtomicBool,
    /// The socket each status named.
    seen: Mutex<Vec<Option<String>>>,
}

impl FakePorts {
    fn new(log: &Arc<Mutex<Vec<String>>>) -> Arc<Self> {
        Arc::new(Self {
            log: log.clone(),
            fail: AtomicBool::new(false),
            seen: Mutex::new(Vec::new()),
        })
    }
}

impl FakePorts {
    fn port(&self, status: &ServerStatus) -> Result<Arc<dyn StreamPort>, String> {
        self.seen.lock().unwrap().push(status.socket.clone());
        if self.fail.load(Ordering::SeqCst) {
            return Err("no client socket".into());
        }
        Ok(Arc::new(LogPort {
            log: self.log.clone(),
            server: MemServer::new(Size::new(80, 24)),
        }))
    }
}

#[derive(Default)]
struct FakeProcs(HashMap<u32, String>);

impl ProcessQuery for FakeProcs {
    fn image_of(&self, pid: u32) -> Option<String> {
        self.0.get(&pid).cloned()
    }
}

/// A gate that never fires during a test (only the cmd switch is typed).
fn quiet_gate() -> GateTiming {
    GateTiming {
        first: Duration::from_secs(600),
        second: Duration::from_secs(600),
        deadline: Duration::from_secs(900),
    }
}

struct Rig {
    log: Arc<Mutex<Vec<String>>>,
    herd: Arc<Herd>,
    ports: Arc<FakePorts>,
    dir: tempfile::TempDir,
}

impl Rig {
    fn new() -> Self {
        let log = Arc::new(Mutex::new(Vec::new()));
        Self {
            herd: Herd::new(&log),
            ports: FakePorts::new(&log),
            log,
            dir: tempfile::tempdir().unwrap(),
        }
    }

    fn scratch(&self, procs: FakeProcs) -> Scratch {
        let client = HerdrClient::new(self.herd.clone(), OwnedPanes::new());
        Scratch::new(
            client,
            self.dir.path().to_path_buf(),
            "100-1".into(),
            Arc::new(procs),
        )
    }

    fn source_with(&self, scratch: Scratch, cap: usize, gate: GateTiming) -> ScratchSource {
        let ports = self.ports.clone();
        let ports: StreamPorts = Box::new(move |status| ports.port(status));
        ScratchSource::new(scratch, ports, ScratchConfig { cap, gate }).unwrap()
    }

    fn source(&self, cap: usize) -> ScratchSource {
        self.source_with(self.scratch(FakeProcs::default()), cap, quiet_gate())
    }

    fn log(&self) -> Vec<String> {
        self.log.lock().unwrap().clone()
    }

    fn count(&self, entry: &str) -> usize {
        self.log().iter().filter(|l| *l == entry).count()
    }

    fn index(&self, entry: &str) -> Option<usize> {
        self.log().iter().position(|l| l == entry)
    }

    fn nth_create(&self, n: usize) -> Option<usize> {
        self.log()
            .iter()
            .enumerate()
            .filter(|(_, l)| *l == "workspace create")
            .nth(n - 1)
            .map(|(i, _)| i)
    }
}

/// How long a test here waits for a create to get somewhere, and how often it looks.
const WAIT: Duration = Duration::from_secs(10);
const POLL: Duration = Duration::from_millis(2);

fn size(cols: u16, rows: u16) -> PaneSize {
    PaneSize::new(cols, rows)
}

fn open(src: &ScratchSource, lane: &str) -> PaneHandle {
    block_on(src.open(lane, size(80, 24))).expect("open")
}

/// The next event within a few seconds.
fn next_event(h: &PaneHandle) -> Option<PaneEvent> {
    let start = Instant::now();
    loop {
        match h.events().try_recv() {
            Ok(ev) => return Some(ev),
            Err(async_channel::TryRecvError::Closed) => return None,
            Err(async_channel::TryRecvError::Empty) => {}
        }
        if start.elapsed() > Duration::from_secs(10) {
            return None;
        }
        std::thread::sleep(Duration::from_millis(2));
    }
}

/// Opens the pane's stream through its target, as the pane does.
fn connect(h: &PaneHandle, size: Size) -> Result<Box<dyn Link>, LinkError> {
    h.stream().port.open(&h.stream().pane, size, 0)
}

#[test]
fn creates_run_one_at_a_time_through_the_queue() {
    let rig = Rig::new();
    let src = rig.source(4);
    rig.herd.hold();
    let fa = src.open("proj/alpha", size(80, 24));
    let fb = src.open("proj/bravo", size(80, 24));
    wait_until("first create", WAIT, POLL, || {
        rig.count("workspace create") == 1
    });
    std::thread::sleep(Duration::from_millis(50));
    assert_eq!(
        rig.count("workspace create"),
        1,
        "the second waits for the first"
    );
    assert_eq!(src.lanes(), vec!["proj/alpha", "proj/bravo"]);
    rig.herd.release(1);
    let a = block_on(fa).unwrap();
    wait_until("second create", WAIT, POLL, || {
        rig.count("workspace create") == 2
    });
    rig.herd.release(1);
    let b = block_on(fb).unwrap();
    assert_eq!(rig.herd.max_in_flight.load(Ordering::SeqCst), 1);
    assert_eq!(a.stream().pane, PaneId("term_1".into()));
    assert_eq!(b.stream().pane, PaneId("term_2".into()));
    drop((a, b));
}

#[test]
fn the_cap_counts_creates_in_flight_and_never_evicts_one() {
    let rig = Rig::new();
    let src = rig.source(2);
    rig.herd.hold();
    let fa = src.open("proj/alpha", size(80, 24));
    let fb = src.open("proj/bravo", size(80, 24));
    // Both slots are creates in flight: nothing can be evicted.
    assert_eq!(
        block_on(src.open("proj/charlie", size(80, 24))).unwrap_err(),
        SourceError::AtCapacity
    );
    rig.herd.release(2);
    let a = block_on(fa).unwrap();
    let _b = block_on(fb).unwrap();
    rig.herd.unhold();
    // Now the least recently used live pane makes room.
    let _c = open(&src, "proj/charlie");
    assert_eq!(src.lanes(), vec!["proj/bravo", "proj/charlie"]);
    assert_eq!(next_event(&a), Some(PaneEvent::Evicted));
    assert_eq!(next_event(&a), None, "the stream ended");
    // The close went through the queue before the third create.
    let close = rig.index("pane close w1:p1").expect("closed");
    assert!(close < rig.nth_create(3).unwrap());
    assert!(
        matches!(connect(&a, Size::new(80, 24)), Err(LinkError::NotFound)),
        "a closed pane's stream is refused"
    );
}

#[test]
fn eviction_follows_least_recent_use() {
    let rig = Rig::new();
    let src = rig.source(3);
    let _a = open(&src, "proj/alpha");
    let b = open(&src, "proj/bravo");
    let _c = open(&src, "proj/charlie");
    src.touch("proj/alpha");
    let _d = open(&src, "proj/delta");
    assert_eq!(next_event(&b), Some(PaneEvent::Evicted));
    assert_eq!(
        src.lanes(),
        vec!["proj/charlie", "proj/alpha", "proj/delta"]
    );
    src.touch("proj/charlie");
    let _e = open(&src, "proj/echo");
    assert_eq!(src.lanes(), vec!["proj/delta", "proj/charlie", "proj/echo"]);
    block_on(src.idle());
    let closes: Vec<String> = rig
        .log()
        .into_iter()
        .filter(|l| l.starts_with("pane close"))
        .collect();
    assert_eq!(closes, vec!["pane close w2:p1", "pane close w1:p1"]);
    // A lane is open once.
    assert_eq!(
        block_on(src.open("proj/echo", size(80, 24))).unwrap_err(),
        SourceError::AlreadyOpen("proj/echo".into())
    );
}

#[test]
fn closing_a_lane_mid_create_waits_for_the_create_then_closes() {
    let rig = Rig::new();
    let src = rig.source(4);
    rig.herd.hold();
    let fa = src.open("proj/alpha", size(80, 24));
    wait_until("create in flight", WAIT, POLL, || {
        rig.count("workspace create") == 1
    });
    src.close("proj/alpha");
    std::thread::sleep(Duration::from_millis(50));
    assert!(
        !rig.log().iter().any(|l| l.starts_with("pane close")),
        "never closed while its create runs"
    );
    // It stays listed until the create returns.
    assert_eq!(src.lanes(), vec!["proj/alpha"]);
    rig.herd.release(1);
    assert_eq!(block_on(fa).unwrap_err(), SourceError::Cancelled);
    block_on(src.idle());
    assert!(rig.index("pane close w1:p1").unwrap() > rig.nth_create(1).unwrap());
    assert!(src.lanes().is_empty());
}

#[test]
fn a_cancelled_create_holds_no_slot_so_held_panes_are_never_evicted() {
    let rig = Rig::new();
    let src = rig.source(2);
    let a = open(&src, "proj/alpha");
    rig.herd.hold();
    let fb = src.open("proj/bravo", size(80, 24));
    wait_until("bravo's create", WAIT, POLL, || {
        rig.count("workspace create") == 2
    });
    // The shell moved on while bravo was being created.
    src.close("proj/bravo");
    let fc = src.open("proj/charlie", size(80, 24));
    rig.herd.release(2);
    assert_eq!(block_on(fb).unwrap_err(), SourceError::Cancelled);
    let _c = block_on(fc).expect("charlie opens without AtCapacity");
    block_on(src.idle());
    // Alpha was never evicted to make room, and is still writable.
    let events: Vec<PaneEvent> = std::iter::from_fn(|| a.events().try_recv().ok()).collect();
    assert!(!events.contains(&PaneEvent::Evicted), "{events:?}");
    assert!(connect(&a, Size::new(80, 24)).is_ok());
    assert_eq!(src.lanes(), vec!["proj/alpha", "proj/charlie"]);
    // Bravo's pane was closed before charlie's create ran: never more than the cap.
    assert!(rig.index("pane close w2:p1").unwrap() < rig.nth_create(3).unwrap());
    assert!(!rig.log().contains(&"pane close w1:p1".to_string()));
}

#[test]
fn opening_a_cancelled_lane_again_queues_behind_its_create() {
    let rig = Rig::new();
    let src = rig.source(4);
    rig.herd.hold();
    let first = src.open("proj/alpha", size(80, 24));
    wait_until("first create", WAIT, POLL, || {
        rig.count("workspace create") == 1
    });
    src.close("proj/alpha");
    // Not AlreadyOpen: it waits for the cancelled create, then makes its own.
    let second = src.open("proj/alpha", size(80, 24));
    rig.herd.release(2);
    assert_eq!(block_on(first).unwrap_err(), SourceError::Cancelled);
    let h = block_on(second).expect("the second open gets a pane");
    block_on(src.idle());
    assert!(rig.index("pane close w1:p1").unwrap() < rig.nth_create(2).unwrap());
    assert!(!rig.log().contains(&"pane close w2:p1".to_string()));
    assert_eq!(src.lanes(), vec!["proj/alpha"]);
    assert!(connect(&h, Size::new(80, 24)).is_ok());
    // A live lane is still open once.
    assert_eq!(
        block_on(src.open("proj/alpha", size(80, 24))).unwrap_err(),
        SourceError::AlreadyOpen("proj/alpha".into())
    );
}

#[test]
fn a_create_queued_behind_a_closed_lane_never_runs() {
    let rig = Rig::new();
    let src = rig.source(4);
    rig.herd.hold();
    let fa = src.open("proj/alpha", size(80, 24));
    let fb = src.open("proj/bravo", size(80, 24));
    wait_until("first create", WAIT, POLL, || {
        rig.count("workspace create") == 1
    });
    src.close("proj/bravo");
    rig.herd.release(1);
    assert!(block_on(fa).is_ok());
    assert_eq!(block_on(fb).unwrap_err(), SourceError::Cancelled);
    assert_eq!(rig.count("workspace create"), 1);
    assert_eq!(src.lanes(), vec!["proj/alpha"]);
}

// Opening a lane creates the pane and nothing else on the server: the handle
// carries the pane's stream target (its terminal id, behind the port the
// server's status named) and the cmd ready gate for the pane to run.
#[test]
fn a_create_hands_back_the_panes_stream_target_and_its_ready_gate() {
    let rig = Rig::new();
    let src = rig.source(4);
    let h = block_on(src.open("proj/alpha", size(100, 30))).unwrap();
    assert_eq!(h.lane(), "proj/alpha");
    assert_eq!(rig.log(), vec!["status server --json", "workspace create"]);
    assert_eq!(*rig.ports.seen.lock().unwrap(), vec![Some("s".to_string())]);
    assert_eq!(h.stream().pane, PaneId("term_1".into()));
    assert_eq!(
        h.readiness(),
        Readiness::Gate {
            n: 1,
            timing: quiet_gate()
        }
    );
    assert!(h.cwd().is_some());
    // The pane connects at its measured size.
    assert!(connect(&h, Size::new(100, 30)).is_ok());
    assert_eq!(rig.log().last().unwrap(), "stream open term_1 100x30");
    // Nothing went down a control stream: there is none.
    assert!(!rig.log().iter().any(|l| l.contains("control")));
}

// The owned-pane port opens a stream only to a terminal this run created and
// still owns; the inner port is never asked for anything else.
#[test]
fn a_stream_is_refused_for_a_terminal_this_process_did_not_create() {
    let log = Arc::new(Mutex::new(Vec::new()));
    let inner: Arc<dyn StreamPort> = Arc::new(LogPort {
        log: log.clone(),
        server: MemServer::new(Size::new(80, 24)),
    });
    let port = OwnedPort::new(inner, OwnedPanes::new());
    let refused = port.open(&PaneId("term_9".into()), Size::new(80, 24), 0);
    assert!(matches!(refused, Err(LinkError::NotFound)));
    assert!(log.lock().unwrap().is_empty(), "never reached the server");
}

#[test]
fn failed_creates_and_attaches_leave_nothing_behind() {
    let rig = Rig::new();
    let src = rig.source(4);
    rig.herd.fail_creates.lock().unwrap().insert(1);
    assert!(matches!(
        block_on(src.open("proj/alpha", size(80, 24))),
        Err(SourceError::Create(_))
    ));
    assert!(src.lanes().is_empty());
    // The lane can be opened again; pane numbers only go up.
    let h = open(&src, "proj/alpha");
    assert_eq!(h.stream().pane, PaneId("term_2".into()));
}

// Without a stream port no pane is created: nothing could show it.
#[test]
fn a_server_without_a_stream_port_creates_no_pane() {
    let rig = Rig::new();
    rig.ports.fail.store(true, Ordering::SeqCst);
    let src = rig.source(4);
    let err = block_on(src.open("proj/alpha", size(80, 24))).unwrap_err();
    assert!(
        matches!(&err, SourceError::Attach(m) if m.contains("no stream port")),
        "{err:?}"
    );
    assert_eq!(rig.count("workspace create"), 0);
    assert!(src.lanes().is_empty());
}

#[test]
fn the_startup_sweep_runs_first_and_skips_a_live_instance() {
    let rig = Rig::new();
    // pid 7 is another live app instance; pid 9 is gone.
    let procs = FakeProcs(
        [(7, crate::server::scratch::APP_IMAGE.to_string())]
            .into_iter()
            .collect(),
    );
    let scratch = rig.scratch(procs);
    let cwd = |run: &str| -> String {
        scratch
            .root()
            .join(run)
            .join("1")
            .to_string_lossy()
            .into_owned()
    };
    let (live_cwd, dead_cwd) = (cwd("50-7"), cwd("50-9"));
    for (run, pane, cwd) in [("50-7", "w7:p1", &live_cwd), ("50-9", "w9:p1", &dead_cwd)] {
        scratch
            .ledger()
            .append(&LedgerEntry::Created {
                run: run.into(),
                n: 1,
                cwd: cwd.clone(),
                workspace_id: "w".into(),
                pane_id: pane.into(),
                terminal_id: "t".into(),
            })
            .unwrap();
    }
    *rig.herd.listing.lock().unwrap() = serde_json::json!({"result":{"panes":[
        {"workspace_id":"w7","pane_id":"w7:p1","terminal_id":"t7","cwd":live_cwd},
        {"workspace_id":"w9","pane_id":"w9:p1","terminal_id":"t9","cwd":dead_cwd},
    ]}})
    .to_string();
    let src = rig.source_with(scratch, 4, quiet_gate());
    let _h = open(&src, "proj/alpha");
    assert_eq!(
        rig.log()[..4],
        [
            "status server --json".to_string(),
            "pane list".into(),
            "pane close w9:p1".into(),
            "workspace create".into(),
        ]
    );
    assert!(!rig.log().iter().any(|l| l.contains("w7:p1")));
    let report = src.sweep_report().unwrap().unwrap();
    let closed: Vec<&str> = report.closed.iter().map(|p| p.pane_id.as_str()).collect();
    assert_eq!(closed, vec!["w9:p1"]);
}

#[test]
fn dropping_the_source_closes_every_pane() {
    let rig = Rig::new();
    let src = rig.source(4);
    let a = open(&src, "proj/alpha");
    let b = open(&src, "proj/bravo");
    drop(src);
    for pane in ["pane close w1:p1", "pane close w2:p1"] {
        assert!(rig.index(pane).is_some(), "{pane}");
    }
    for h in [&a, &b] {
        assert_eq!(next_event(h), Some(PaneEvent::Evicted));
        assert_eq!(next_event(h), None);
        assert!(matches!(
            connect(h, Size::new(80, 24)),
            Err(LinkError::NotFound)
        ));
    }
}

#[test]
fn dropping_the_source_mid_create_closes_that_pane_when_it_returns() {
    let rig = Rig::new();
    let src = rig.source(4);
    rig.herd.hold();
    let fa = src.open("proj/alpha", size(80, 24));
    let fb = src.open("proj/bravo", size(80, 24));
    wait_until("create in flight", WAIT, POLL, || {
        rig.count("workspace create") == 1
    });
    let herd = rig.herd.clone();
    let releaser = std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(50));
        herd.release(1);
    });
    drop(src);
    releaser.join().unwrap();
    assert_eq!(block_on(fa).unwrap_err(), SourceError::ShutDown);
    assert_eq!(block_on(fb).unwrap_err(), SourceError::ShutDown);
    assert_eq!(rig.count("workspace create"), 1, "the queued one never ran");
    assert!(rig.index("pane close w1:p1").unwrap() > rig.nth_create(1).unwrap());
}

#[test]
fn scratch_roots_never_point_at_the_keitora_home() {
    let root = scratch_root();
    assert!(root.starts_with(std::env::temp_dir()));
    assert!(!root.to_string_lossy().contains(".keitora"));
    assert!(Path::new(&root).ends_with(Path::new("keitora").join("scratch")));
}
