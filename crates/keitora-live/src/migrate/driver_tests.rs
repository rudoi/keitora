use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use keitora_core::locks::lock;
use keitora_tasks::{CliKind, LocalStore};

use super::super::files::{testing::Failing, Disk};
use super::super::journal::{ServerRecord, Unmatched};
use super::*;
use crate::server::isolation::{Peer, ProcessFacts, SocketPaths};

const OLD: u32 = 4000;
const SHELL_PID: u32 = 4001;
const START: u64 = 7_000_000_000;
const UID: u32 = 501;

/// The machine the fakes share: the old server, the old app and the new app.
#[derive(Default)]
struct World {
    /// The old server's start, while it runs.
    server: Option<u64>,
    /// Processes under it.
    under: Vec<(u32, u64)>,
    /// Ignores a stop.
    deaf: bool,
    /// A process under it that outlives it.
    lingers: bool,
    stops: Vec<(u32, u64)>,
    calls: Vec<String>,
    panes: String,
    /// Changes every pane list read.
    shifting: bool,
    app_running: bool,
    /// The old app comes back right after the final check.
    app_returns: bool,
    data_held: bool,
    new_ready: bool,
    /// The new app's files, as written: `<key>/<wt>` -> what.
    written: BTreeMap<String, String>,
    writes: u32,
    write_fails: bool,
    released: u32,
    answers: Answers,
    asked: Vec<String>,
}

#[derive(Clone, Copy, Default)]
struct Answers {
    unmatched: bool,
    restart: Option<RestartAnswer>,
    app_check_again: u32,
}

type Shared = Arc<Mutex<World>>;

struct Sockets(Shared, SocketPaths);

impl OldSockets for Sockets {
    fn paths(&self) -> &SocketPaths {
        &self.1
    }
    fn folder_is_ours(&self) -> bool {
        true
    }
    fn socket_is_ours(&self, _: &Path) -> bool {
        true
    }
    fn probe(&self, _: &Path) -> EndpointProbe {
        match lock(&self.0).server {
            Some(_) => EndpointProbe::Present,
            None => EndpointProbe::Absent,
        }
    }
    fn peer(&self, _: &Path) -> Option<Peer> {
        lock(&self.0).server.map(|_| Peer {
            pid: OLD,
            uid: Some(UID),
        })
    }
}

struct WorldProcs(Shared);

impl Procs for WorldProcs {
    fn facts(&self, pid: u32) -> Option<ProcessFacts> {
        let w = lock(&self.0);
        let run = |image: &str, start_time| ProcessFacts {
            alive: true,
            image: image.into(),
            start_time,
            uid: Some(UID),
        };
        match (pid, w.server) {
            (OLD, Some(start)) => Some(run("/opt/bin/herdr", start)),
            _ => w
                .under
                .iter()
                .find(|(p, _)| *p == pid)
                .map(|(_, s)| run("/bin/zsh", *s)),
        }
    }
    fn args(&self, pid: u32) -> Option<Vec<String>> {
        (pid == OLD).then(|| vec!["herdr".into(), "server".into()])
    }
    fn descendants(&self, pid: u32) -> Option<Vec<(u32, u64)>> {
        Some(match pid {
            OLD => lock(&self.0).under.clone(),
            _ => Vec::new(),
        })
    }
    fn my_uid(&self) -> u32 {
        UID
    }
    fn my_pid(&self) -> u32 {
        10
    }
}

struct Cli(Shared);

impl OldCli for Cli {
    fn call(&self, server: &ServerRecord, call: MigrationCall) -> Result<String, String> {
        let mut w = lock(&self.0);
        w.calls.push(call.argv().join(" "));
        if w.server != Some(server.start_time) || server.pid != OLD {
            return Err("no server".into());
        }
        match call {
            MigrationCall::Status => Ok("{\"running\":true}".into()),
            MigrationCall::PaneList => {
                let text = w.panes.clone();
                if w.shifting {
                    w.panes = match w.panes.contains("w1:p") {
                        true => w.panes.replace("w1:p", "w1:q"),
                        false => w.panes.replace("w1:q", "w1:p"),
                    };
                }
                Ok(text)
            }
            MigrationCall::ServerStop(permit) => {
                let s = permit.server();
                w.stops.push((s.pid, s.start_time));
                if !w.deaf {
                    w.server = None;
                    if !w.lingers {
                        w.under.clear();
                    }
                }
                Ok(String::new())
            }
        }
    }
}

struct App(Shared);

impl OldApp for App {
    fn running(&self) -> bool {
        lock(&self.0).app_running
    }
    fn data_free(&self) -> bool {
        !lock(&self.0).data_held
    }
}

/// Time passes only when slept.
#[derive(Default)]
struct Clock(AtomicU64);

impl super::Clock for Arc<Clock> {
    fn now_secs(&self) -> u64 {
        1_000 + self.0.load(Ordering::SeqCst) / 1000
    }
    fn sleep(&self, d: Duration) {
        self.0.fetch_add(d.as_millis() as u64, Ordering::SeqCst);
    }
}

struct New(Shared, PathBuf);

impl NewSide for New {
    fn server_ready(&self) -> bool {
        lock(&self.0).new_ready
    }
    fn server_pids(&self) -> Vec<u32> {
        vec![20]
    }
    fn lanes(&self) -> Result<Vec<Lane>, String> {
        Ok(["alpha", "bravo", "charlie"]
            .iter()
            .map(|w| Lane {
                key: "proj".into(),
                project: "proj".into(),
                worktree: w.to_string(),
                dir: self.1.join("proj").join(w),
            })
            .collect())
    }
    fn cleared(&self) -> std::collections::BTreeSet<(String, String, String)> {
        Default::default()
    }
    fn sessions_file(&self) -> PathBuf {
        self.1.join("data/herdr/sessions.json")
    }
    fn copy_resume(&self, to: &Path) -> Result<(), String> {
        #[allow(clippy::disallowed_methods)] // a test's own DB in a temp folder
        let db = LocalStore::open(&self.1.join("new.db").to_string_lossy()).unwrap();
        db.copy_into(to).map_err(|e| e.to_string())
    }
    fn fingerprints(&self, sessions: &[SavedSession]) -> BTreeMap<String, String> {
        let w = lock(&self.0);
        sessions
            .iter()
            .map(|s| {
                let k = format!("{}/{}", s.key, s.worktree);
                let v = w.written.get(&k).cloned().unwrap_or_default();
                (k, v)
            })
            .collect()
    }
    fn write(
        &self,
        sessions: &[SavedSession],
        _before: &BTreeMap<String, String>,
    ) -> Result<(), String> {
        let mut w = lock(&self.0);
        if w.write_fails {
            return Err("disk full".into());
        }
        w.writes += 1;
        for s in sessions {
            let what = format!("{:?} {:?}", s.kind, s.conversation);
            w.written.insert(format!("{}/{}", s.key, s.worktree), what);
        }
        Ok(())
    }
    fn results(&self, sessions: &[SavedSession]) -> BTreeMap<String, SessionResult> {
        sessions
            .iter()
            .map(|s| (format!("{}/{}", s.key, s.worktree), SessionResult::Resumed))
            .collect()
    }
}

struct Person(Shared);

impl Ask for Person {
    fn old_app_open(&self) -> bool {
        let mut w = lock(&self.0);
        w.asked.push("old app".into());
        if w.answers.app_check_again == 0 {
            return false;
        }
        w.answers.app_check_again -= 1;
        w.app_running = false;
        true
    }
    fn unmatched(&self, plan: &Plan) -> bool {
        let mut w = lock(&self.0);
        w.asked.push(format!("unmatched {}", plan.unmatched.len()));
        w.answers.unmatched
    }
    fn restart_old(&self, count: usize) -> RestartAnswer {
        let mut w = lock(&self.0);
        w.asked.push(format!("restart {count}"));
        w.answers.restart.unwrap_or(RestartAnswer::NotNow)
    }
    fn process_left(&self, what: &str) -> bool {
        lock(&self.0).asked.push(format!("left {what}"));
        false
    }
    fn working(&self) {}
}

struct Hold(Shared);

impl Drop for Hold {
    fn drop(&mut self) {
        lock(&self.0).released += 1;
    }
}

/// When the old app comes back.
struct ReturningApp(Shared, AtomicBool);

impl OldApp for ReturningApp {
    fn running(&self) -> bool {
        let w = lock(&self.0);
        // It is back once the old server was asked for its status (the final check).
        w.app_returns && w.calls.iter().any(|c| c.starts_with("status")) && {
            self.1.store(true, Ordering::SeqCst);
            true
        }
    }
    fn data_free(&self) -> bool {
        true
    }
}

const PANE: &str =
    r#"{"workspace_id":"w1","pane_id":"w1:p@","terminal_id":"t@","cwd":"=CWD="+AGENT+}"#;

struct Rig {
    _dir: tempfile::TempDir,
    root: PathBuf,
    world: Shared,
    clock: Arc<Clock>,
}

impl Rig {
    /// An old server with a shell in `alpha` and a Claude in `bravo`.
    fn new() -> Rig {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().to_path_buf();
        for w in ["alpha", "bravo", "charlie"] {
            std::fs::create_dir_all(root.join("proj").join(w)).unwrap();
        }
        std::fs::create_dir_all(root.join("data/herdr")).unwrap();
        std::fs::create_dir_all(root.join("old/herdr")).unwrap();
        #[allow(clippy::disallowed_methods)] // a test's own DB in a temp folder
        let old = LocalStore::open(&root.join("old/herdr/resume.db").to_string_lossy()).unwrap();
        old.resume_observe(
            "proj",
            "bravo",
            CliKind::Claude,
            Some("c-1"),
            "herdr:claude",
            true,
            1,
        )
        .unwrap();
        drop(old);
        let world = World {
            server: Some(START),
            under: vec![(SHELL_PID, START + 5)],
            new_ready: true,
            ..World::default()
        };
        let r = Rig {
            _dir: dir,
            root,
            world: Arc::new(Mutex::new(world)),
            clock: Arc::default(),
        };
        r.panes(&[("1", "alpha", None), ("2", "bravo", Some("claude"))]);
        r
    }

    fn panes(&self, panes: &[(&str, &str, Option<&str>)]) {
        let list: Vec<String> = panes
            .iter()
            .map(|(n, wt, agent)| {
                let cwd = self.root.join("proj").join(wt);
                let agent = agent.map_or(String::new(), |a| format!(r#","agent":"{a}""#));
                PANE.replace('@', n)
                    .replace("=CWD=", &cwd.to_string_lossy())
                    .replace("+AGENT+", &agent)
            })
            .collect();
        lock(&self.world).panes = format!(r#"{{"result":{{"panes":[{}]}}}}"#, list.join(","));
    }

    fn w(&self) -> std::sync::MutexGuard<'_, World> {
        lock(&self.world)
    }

    fn parts(&self, files: Box<dyn Files>) -> Parts {
        let s = &self.world;
        Parts {
            data: self.root.join("data"),
            old_herdr: self.root.join("old/herdr"),
            files,
            old_app: Box::new(App(s.clone())),
            sockets: Box::new(Sockets(
                s.clone(),
                SocketPaths::live(&self.root.join("old")),
            )),
            procs: Box::new(WorldProcs(s.clone())),
            cli: Box::new(Cli(s.clone())),
            clock: Box::new(self.clock.clone()),
            new: Box::new(New(s.clone(), self.root.clone())),
            ask: Box::new(Person(s.clone())),
            hold: Some(Box::new(Hold(s.clone()))),
        }
    }

    fn run(&self) -> Report {
        self.run_with(Box::new(Disk))
    }

    fn run_with(&self, files: Box<dyn Files>) -> Report {
        let report = Move::new(self.parts(files)).run().unwrap();
        assert_eq!(std::mem::take(&mut self.w().released), 1, "one release");
        report
    }

    fn journal(&self) -> Option<Journal> {
        JournalFile::in_data(&self.root.join("data"))
            .load(&Disk)
            .unwrap()
    }

    fn state(&self) -> Option<State> {
        self.journal().map(|j| j.state)
    }

    fn written(&self) -> Vec<String> {
        let w = self.w();
        w.written.iter().map(|(k, v)| format!("{k} {v}")).collect()
    }

    fn backups(&self) -> usize {
        std::fs::read_dir(self.root.join("data").join(backup::DIR)).map_or(0, |d| d.count())
    }
}

fn left_alone(r: &Report) -> &str {
    match &r.outcome {
        Outcome::LeftAlone(why) => why,
        other => panic!("{other:?}"),
    }
}

const BOTH: [&str; 2] = ["proj/alpha Shell None", "proj/bravo Agent Some(\"c-1\")"];

#[test]
fn the_old_server_is_stopped_and_its_sessions_written() {
    let r = Rig::new();
    let report = r.run();
    assert_eq!(
        report,
        Report {
            outcome: Outcome::Done,
            moved: 2
        }
    );
    assert_eq!(r.w().stops, [(OLD, START)]);
    assert_eq!(r.written(), BOTH);
    assert_eq!(r.state(), Some(State::Done));
    let j = r.journal().unwrap();
    assert_eq!(
        j.processes,
        [ProcRecord {
            pid: SHELL_PID,
            start_time: START + 5
        }]
    );
    assert_eq!(r.backups(), 1);
    assert!(r.w().asked.is_empty());
    // Never again.
    let again = r.run();
    assert_eq!((again.outcome, r.w().stops.len()), (Outcome::Done, 1));
}

#[test]
fn nothing_old_is_done_with_no_question() {
    let r = Rig::new();
    r.w().server = None;
    std::fs::remove_dir_all(r.root.join("old")).unwrap();
    assert_eq!(r.run().outcome, Outcome::Done);
    assert_eq!(r.state(), Some(State::Done));
    assert!(r.w().asked.is_empty() && r.w().calls.is_empty());
}

#[test]
fn with_no_server_its_agents_come_back_only_when_the_person_says() {
    let r = Rig::new();
    r.w().server = None;
    let keymap = r#"{"version":2,"should_be_running":[{"project":"proj","worktree":"bravo"}]}"#;
    std::fs::write(r.root.join("old/herdr/keymap.json"), keymap).unwrap();
    // Not now: asked again next time.
    let first = r.run();
    assert_eq!(left_alone(&first), "you chose to leave them running");
    assert_eq!(r.w().asked, ["restart 1"]);
    r.w().answers.restart = Some(RestartAnswer::Restart);
    assert_eq!(r.run().outcome, Outcome::Done);
    assert_eq!(r.written(), ["proj/bravo Agent Some(\"c-1\")"]);
    assert!(r.w().stops.is_empty());
}

#[test]
fn with_no_server_never_means_never() {
    let r = Rig::new();
    r.w().server = None;
    let keymap = r#"{"version":2,"should_be_running":[{"project":"proj","worktree":"bravo"}]}"#;
    std::fs::write(r.root.join("old/herdr/keymap.json"), keymap).unwrap();
    r.w().answers.restart = Some(RestartAnswer::Never);
    assert_eq!(r.run().outcome, Outcome::Done);
    assert!(r.written().is_empty());
    r.run();
    assert_eq!(r.w().asked, ["restart 1"]);
}

#[test]
fn unmatched_panes_are_asked_about_and_leaving_them_stops_nothing() {
    let r = Rig::new();
    r.panes(&[("1", "alpha", None), ("2", "../elsewhere", None)]);
    let report = r.run();
    assert_eq!(left_alone(&report), "you chose to leave them running");
    assert_eq!(r.w().asked, ["unmatched 1"]);
    assert!(r.w().stops.is_empty() && r.written().is_empty());
    assert_eq!(r.state(), Some(State::LeftAlone));
    r.w().answers.unmatched = true;
    assert_eq!(r.run().outcome, Outcome::Done);
    assert_eq!(r.written(), ["proj/alpha Shell None"]);
    let j = r.journal().unwrap();
    assert_eq!(j.unmatched.len(), 1);
    let Unmatched { what, .. } = &j.unmatched[0];
    assert_eq!(what, "shell");
}

#[test]
fn panes_that_keep_changing_while_asked_leave_it_alone() {
    let r = Rig::new();
    r.panes(&[("1", "alpha", None), ("2", "../elsewhere", None)]);
    {
        let mut w = r.w();
        w.answers.unmatched = true;
        w.shifting = true;
    }
    let report = r.run();
    assert_eq!(left_alone(&report), "the old terminals kept changing");
    assert!(r.w().stops.is_empty());
}

#[test]
fn an_old_app_that_comes_back_before_the_stop_stops_nothing() {
    let r = Rig::new();
    let mut parts = r.parts(Box::new(Disk));
    r.w().app_returns = true;
    parts.old_app = Box::new(ReturningApp(r.world.clone(), AtomicBool::new(false)));
    // Found open right before the stop: nothing is sent, and the server is reported as
    // still running.
    let report = Move::new(parts).run().unwrap();
    assert!(matches!(report.outcome, Outcome::Stuck(_)), "{report:?}");
    assert!(r.w().stops.is_empty());
    assert!(r.written().is_empty());
}

#[test]
fn the_old_app_still_open_is_waited_for_then_asked_about() {
    let r = Rig::new();
    r.w().app_running = true;
    let report = r.run();
    assert_eq!(left_alone(&report), "the old Keitora is still open");
    assert_eq!(r.w().asked, ["old app"]);
    r.w().app_running = true;
    r.w().answers.app_check_again = 1;
    assert_eq!(r.run().outcome, Outcome::Done);
}

#[test]
fn data_another_app_holds_is_left_alone() {
    let r = Rig::new();
    r.w().data_held = true;
    let report = r.run();
    assert_eq!(
        left_alone(&report),
        "another Keitora may be using this data"
    );
    assert!(r.w().asked.is_empty() && r.w().calls.is_empty());
}

#[test]
fn a_new_server_that_isn_t_ready_stops_nothing() {
    let r = Rig::new();
    r.w().new_ready = false;
    assert!(left_alone(&r.run()).contains("isn't ready"));
    assert!(r.w().stops.is_empty());
}

#[test]
fn a_server_that_will_not_stop_is_reported_and_nothing_is_written() {
    let r = Rig::new();
    r.w().deaf = true;
    let report = r.run();
    let Outcome::Stuck(why) = report.outcome else {
        panic!("{report:?}")
    };
    assert!(
        why.contains("PID 4000") && why.contains("did not stop it"),
        "{why}"
    );
    assert!(r.written().is_empty());
    assert_eq!(r.state(), Some(State::StopSent));
}

#[test]
fn a_process_left_behind_is_named_and_nothing_is_written() {
    let r = Rig::new();
    r.w().lingers = true;
    let report = r.run();
    let Outcome::Stuck(why) = report.outcome else {
        panic!("{report:?}")
    };
    assert!(why.contains("PID 4001"), "{why}");
    assert_eq!(r.w().asked.len(), 1);
    assert!(r.written().is_empty());
    // Once it is gone, the next start goes on.
    r.w().under.clear();
    assert_eq!(r.run().outcome, Outcome::Done);
    assert_eq!(r.written(), BOTH);
    assert_eq!(r.w().stops.len(), 1);
}

#[test]
fn a_different_server_after_the_stop_is_left_alone_and_nothing_written() {
    let r = Rig::new();
    r.w().deaf = true;
    r.run();
    // It restarted itself: another start time.
    r.w().server = Some(START + 99);
    let report = r.run();
    assert!(matches!(report.outcome, Outcome::Stuck(_)), "{report:?}");
    assert_eq!(r.w().stops, [(OLD, START)]);
    assert!(r.written().is_empty());
}

#[test]
fn every_failing_file_call_before_the_stop_stops_nothing() {
    let calls = {
        let r = Rig::new();
        let f = Arc::new(Failing::at(usize::MAX));
        struct Shared(Arc<Failing>);
        impl Files for Shared {
            fn read(&self, p: &Path) -> std::io::Result<Vec<u8>> {
                self.0.read(p)
            }
            fn write(&self, p: &Path, b: &[u8]) -> std::io::Result<()> {
                self.0.write(p, b)
            }
            fn new_dir(&self, p: &Path) -> std::io::Result<()> {
                self.0.new_dir(p)
            }
        }
        r.run_with(Box::new(Shared(f.clone())));
        f.calls()
    };
    for at in 0..calls {
        let r = Rig::new();
        let report = r.run_with(Box::new(Failing::at(at)));
        let stopped = !r.w().stops.is_empty();
        match report.outcome {
            Outcome::Done => {}
            Outcome::LeftAlone(_) => assert!(!stopped, "call {at}"),
            Outcome::Stuck(_) => {}
        }
        // Whatever failed, the next start ends with every session moved, and one stop.
        assert_eq!(r.run().outcome, Outcome::Done, "call {at}");
        assert_eq!(r.written(), BOTH, "call {at}");
        assert_eq!(r.w().stops.len(), 1, "call {at}");
    }
}

#[test]
fn a_write_that_fails_after_the_stop_is_tried_again_next_start() {
    let r = Rig::new();
    r.w().write_fails = true;
    let report = r.run();
    assert!(matches!(report.outcome, Outcome::Stuck(_)));
    assert_eq!(r.state(), Some(State::Stopped));
    r.w().write_fails = false;
    assert_eq!(r.run().outcome, Outcome::Done);
    assert_eq!(r.written(), BOTH);
    assert_eq!(r.w().stops.len(), 1);
}

#[test]
fn an_unreadable_journal_is_reported_and_left_as_it_is() {
    let r = Rig::new();
    let path = r.root.join("data").join(super::super::journal::FILE);
    std::fs::write(&path, "{\"version\":9}").unwrap();
    let report = r.run();
    assert!(matches!(report.outcome, Outcome::Stuck(_)));
    assert_eq!(std::fs::read_to_string(&path).unwrap(), "{\"version\":9}");
    assert!(r.w().calls.is_empty());
}

/// More steps than any move takes: a loop over crash points past it is a move that never
/// gets there.
const CRASH_STEPS_MAX: usize = 500;

/// A crash after any action, then a start again from the files: one stop, to the server
/// that was found, and every session written once it ends.
#[test]
fn a_crash_at_any_step_is_safe_to_start_again() {
    let full = {
        let mut n = 0;
        loop {
            let r = Rig::new();
            if Move::new(r.parts(Box::new(Disk)))
                .crash_after(n)
                .run()
                .is_some()
            {
                break n;
            }
            n += 1;
            assert!(n < CRASH_STEPS_MAX, "the move never ended");
        }
    };
    assert!(full > 10, "{full}");
    for at in 0..full {
        let r = Rig::new();
        assert!(Move::new(r.parts(Box::new(Disk)))
            .crash_after(at)
            .run()
            .is_none());
        // A new process, with a hold of its own.
        r.w().released = 0;
        let report = r.run();
        assert_eq!(report.outcome, Outcome::Done, "crash after {at}");
        assert_eq!(r.written(), BOTH, "crash after {at}");
        assert_eq!(r.w().stops, [(OLD, START)], "crash after {at}");
        assert!(r.w().writes <= 2, "crash after {at}");
    }
}

/// A crash, then the old server restarted itself before the next start.
#[test]
fn a_crash_after_the_stop_then_another_server_stops_nothing_more() {
    let r = Rig::new();
    r.w().deaf = true;
    let mut n = 0;
    loop {
        let r2 = Rig::new();
        r2.w().deaf = true;
        Move::new(r2.parts(Box::new(Disk))).crash_after(n).run();
        if !r2.w().stops.is_empty() {
            break;
        }
        n += 1;
        assert!(n < CRASH_STEPS_MAX, "the move never reached its stop");
    }
    Move::new(r.parts(Box::new(Disk))).crash_after(n + 1).run();
    assert_eq!(r.w().stops.len(), 1);
    r.w().server = Some(START + 50);
    r.w().released = 0;
    let report = r.run();
    assert!(matches!(report.outcome, Outcome::Stuck(_)));
    assert_eq!(r.w().stops.len(), 1);
    assert!(r.written().is_empty());
}
