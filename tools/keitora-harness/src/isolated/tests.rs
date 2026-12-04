use super::*;
use crate::fake_runner::FakeRunner;
use std::collections::HashMap;
use std::process::Command;

fn os_vars(pairs: &[(&str, &str)]) -> Vec<(OsString, OsString)> {
    pairs
        .iter()
        .map(|(k, v)| (OsString::from(k), OsString::from(v)))
        .collect()
}

const PROFILE: &str = r"C:\Users\x";
const PERF: &str = r"C:\Users\x\AppData\Local\Temp\keitora-perf";
const RUN: &str = "kgp-a1b2c3d4";
const HOME: &str = concat!(
    r"C:\Users\x\AppData\Local\Temp\keitora-perf\",
    "kgp-a1b2c3d4"
);
const BIN: &str = r"D:\scratch\herdr-target\release\herdr.exe";
/// The fork's release binary, as the isolated side may run it.
const FORK_BIN: &str = r"D:\scratch\herdr-build\target-stream\release\keitora-herdr.exe";
const LIVE_EXE: &str =
    r"C:\Users\x\.herdr\packages\standalone\releases\0.9.5-x86_64-pc-windows-msvc\herdr.exe";
const LIVE_PID: u32 = 4242;
const CHILD_PID: u32 = 7000;
const CHILD_START: u64 = 100;

/// A process running the isolated binary, started at `start_time`.
fn iso_proc(start_time: u64) -> ProcessFacts {
    ProcessFacts {
        alive: true,
        image: BIN.into(),
        start_time,
        uid: None,
    }
}

fn kh() -> PathBuf {
    PathBuf::from(PROFILE).join(".keitora")
}

fn live_config() -> PathBuf {
    kh().join("herdr").join("config").join("herdr")
}

fn packages() -> PathBuf {
    PathBuf::from(PROFILE).join(".herdr").join("packages")
}

fn file(name: &str, len: u64) -> EntryFacts {
    EntryFacts {
        name: name.into(),
        is_dir: false,
        mtime_ns: Some(1),
        len: Some(len),
    }
}

fn dir(name: &str) -> EntryFacts {
    EntryFacts {
        name: name.into(),
        is_dir: true,
        mtime_ns: Some(1),
        len: None,
    }
}

// ---- fakes ----

/// The env of one spawned server: `(name, value or removed)`.
type SpawnedEnv = Vec<(String, Option<String>)>;

#[derive(Default)]
struct FakeProcState {
    exited: Option<i32>,
    terminated: bool,
    job: Vec<u32>,
    /// try_wait keeps saying "running" even after the Job is terminated.
    stubborn: bool,
    cpu: CpuSample,
}

struct FakeProc {
    pid: u32,
    state: Arc<Mutex<FakeProcState>>,
}

impl ServerProcess for FakeProc {
    fn pid(&self) -> u32 {
        self.pid
    }
    fn exit_waiter(&self) -> io::Result<ExitWaiter> {
        let state = self.state.clone();
        // The fake has no handle to block on: it watches its state, and gives
        // up once nothing else holds it.
        Ok(Box::new(move || loop {
            if let Some(code) = state.lock().unwrap().exited {
                return Some(code);
            }
            if Arc::strong_count(&state) == 1 {
                return None;
            }
            std::thread::sleep(Duration::from_millis(1));
        }))
    }
    fn try_wait(&mut self) -> io::Result<Option<i32>> {
        Ok(self.state.lock().unwrap().exited)
    }
    fn wait_exit(&mut self, _timeout: Duration) -> io::Result<Option<i32>> {
        self.try_wait()
    }
    fn terminate_job(&mut self) -> io::Result<()> {
        let mut s = self.state.lock().unwrap();
        s.terminated = true;
        if !s.stubborn {
            s.exited = Some(1);
            s.job.clear();
        }
        Ok(())
    }
    fn job_pids(&self) -> io::Result<Vec<u32>> {
        Ok(self.state.lock().unwrap().job.clone())
    }
    fn cpu(&self) -> io::Result<CpuSample> {
        Ok(self.state.lock().unwrap().cpu)
    }
}

#[derive(Default)]
struct FakeOs {
    files: Mutex<HashMap<PathBuf, String>>,
    dirs: Mutex<HashMap<PathBuf, Vec<EntryFacts>>>,
    home_state: Mutex<Option<DirState>>,
    processes: Mutex<HashMap<u32, ProcessFacts>>,
    pipes: Mutex<HashMap<String, PipeProbe>>,
    image_pids: Mutex<Vec<u32>>,
    /// `(pid, parent pid)` for the process snapshot.
    parents: Mutex<Vec<(u32, u32)>>,
    killed: Mutex<Vec<u32>>,
    spawned: Mutex<Vec<SpawnedEnv>>,
    proc_state: Arc<Mutex<FakeProcState>>,
    /// Markers the "server" writes on spawn: (api pid, client pid).
    spawn_markers: Mutex<Option<(u32, u32)>>,
    assign_fails: bool,
    /// Give the live PID a new start time when the server is spawned, as a
    /// watchdog restart would.
    restart_live_on_spawn: bool,
    /// The "server" writes no log into its home.
    no_server_log: bool,
    /// The isolated binary is the fork ([`FORK_BIN`]), which writes its log
    /// under `config\keitora-herdr`.
    fork: bool,
    /// Write the log here instead of where the build writes it.
    log_dir_override: Option<PathBuf>,
}

impl FakeOs {
    fn bin(&self) -> &'static str {
        if self.fork {
            FORK_BIN
        } else {
            BIN
        }
    }
}

impl IsolationOs for FakeOs {
    fn read_file(&self, path: &Path) -> io::Result<String> {
        self.files
            .lock()
            .unwrap()
            .get(path)
            .cloned()
            .ok_or_else(|| io::Error::from(io::ErrorKind::NotFound))
    }
    fn write_file(&self, path: &Path, contents: &str) -> io::Result<()> {
        self.files
            .lock()
            .unwrap()
            .insert(path.to_path_buf(), contents.into());
        Ok(())
    }
    fn create_dir_all(&self, _path: &Path) -> io::Result<()> {
        Ok(())
    }
    fn dir_state(&self, _path: &Path) -> io::Result<DirState> {
        Ok(self.home_state.lock().unwrap().unwrap_or(DirState::Missing))
    }
    fn list_dir(&self, path: &Path) -> io::Result<Vec<EntryFacts>> {
        self.dirs
            .lock()
            .unwrap()
            .get(path)
            .cloned()
            .ok_or_else(|| io::Error::from(io::ErrorKind::NotFound))
    }
    fn process(&self, pid: u32) -> Option<ProcessFacts> {
        self.processes.lock().unwrap().get(&pid).cloned()
    }
    fn pipe_probe(&self, name: &str) -> PipeProbe {
        self.pipes
            .lock()
            .unwrap()
            .get(name)
            .copied()
            .unwrap_or(PipeProbe::Absent)
    }
    fn processes(&self, image_norm: &str) -> ProcessTable {
        assert_eq!(image_norm, normalize_path(self.bin()));
        let killed = self.killed.lock().unwrap().clone();
        ProcessTable {
            parents: self.parents.lock().unwrap().clone(),
            image_pids: self
                .image_pids
                .lock()
                .unwrap()
                .iter()
                .copied()
                .filter(|p| !killed.contains(p))
                .collect(),
        }
    }
    fn kill_pid(&self, pid: u32, _image_norm: &str) -> io::Result<()> {
        self.killed.lock().unwrap().push(pid);
        Ok(())
    }
    fn spawn_in_job(
        &self,
        cmd: Command,
        _log_dir: &Path,
    ) -> Result<Box<dyn ServerProcess>, IsolationError> {
        let envs = cmd
            .get_envs()
            .map(|(k, v)| {
                (
                    k.to_string_lossy().into_owned(),
                    v.map(|v| v.to_string_lossy().into_owned()),
                )
            })
            .collect();
        self.spawned.lock().unwrap().push(envs);
        if self.assign_fails {
            return Err(IsolationError::JobAssign("denied".into()));
        }
        self.proc_state.lock().unwrap().job = vec![CHILD_PID];
        self.processes.lock().unwrap().insert(
            CHILD_PID,
            ProcessFacts {
                alive: true,
                image: self.bin().into(),
                start_time: CHILD_START,
                uid: None,
            },
        );
        if self.restart_live_on_spawn {
            if let Some(p) = self.processes.lock().unwrap().get_mut(&LIVE_PID) {
                p.start_time += 1;
            }
        }
        if let Some((a, c)) = *self.spawn_markers.lock().unwrap() {
            let iso = SocketPaths::isolated(&iso_env()).unwrap();
            let socket_dir = iso.api.parent().unwrap().to_path_buf();
            let build = if self.fork { FORK_APP_DIR } else { "herdr" };
            let log_dir = self
                .log_dir_override
                .clone()
                .unwrap_or_else(|| PathBuf::from(HOME).join("config").join(build));
            let mut d = self.dirs.lock().unwrap();
            for name in ["herdr.sock", "herdr-client.sock"] {
                d.entry(socket_dir.clone())
                    .or_default()
                    .push(file(name, 30));
            }
            if !self.no_server_log {
                d.entry(log_dir).or_default().push(file(SERVER_LOG, 30));
            }
            drop(d);
            let mut f = self.files.lock().unwrap();
            f.insert(iso.api, format!("{a}:111"));
            f.insert(iso.client, format!("{c}:111"));
        }
        Ok(Box::new(FakeProc {
            pid: CHILD_PID,
            state: self.proc_state.clone(),
        }))
    }
}

fn target() -> IsolatedTarget {
    target_for(BIN)
}

fn target_for(bin: &str) -> IsolatedTarget {
    IsolatedTarget::new(
        bin.into(),
        HOME.into(),
        &os_vars(&[("USERPROFILE", PROFILE)]),
    )
    .unwrap()
}

fn iso_env() -> HerdrEnv {
    iso_env_for(&target())
}

fn iso_env_for(target: &IsolatedTarget) -> HerdrEnv {
    isolated_env(
        target,
        &os_vars(&[
            ("USERPROFILE", PROFILE),
            (
                "HERDR_SOCKET_PATH",
                r"C:\Users\x\.keitora\herdr\config\herdr\herdr.sock",
            ),
            ("KEITORA_PERF_TIMER", "1"),
        ]),
    )
}

fn paths() -> LivePaths {
    LivePaths {
        profile: PROFILE.into(),
        keitora_home: kh(),
        live_exe: LIVE_EXE.into(),
        perf_root: PERF.into(),
    }
}

fn live_status() -> String {
    let sock = SocketPaths::live(&kh()).api;
    serde_json::json!({"running": true, "version": "0.9.5", "socket": sock.to_string_lossy()})
        .to_string()
}

fn iso_status(running: bool, detached: Option<bool>) -> String {
    let sock = SocketPaths::isolated(&iso_env()).unwrap().api;
    let mut v = serde_json::json!({"running": running, "socket": sock.to_string_lossy()});
    if let Some(d) = detached {
        v["capabilities"] = serde_json::json!({"detached_server_daemon": d});
    }
    v.to_string()
}

struct World {
    os: Arc<FakeOs>,
    live: Arc<FakeRunner>,
    iso: Arc<FakeRunner>,
}

impl World {
    fn new() -> Self {
        let os = FakeOs::default();
        let live = SocketPaths::live(&kh());
        {
            let mut f = os.files.lock().unwrap();
            f.insert(live.api, format!("{LIVE_PID}:999"));
            f.insert(live.client, format!("{LIVE_PID}:999"));
        }
        os.processes.lock().unwrap().insert(
            LIVE_PID,
            ProcessFacts {
                alive: true,
                image: LIVE_EXE.into(),
                start_time: 5,
                uid: None,
            },
        );
        {
            let mut d = os.dirs.lock().unwrap();
            d.insert(
                live_config(),
                vec![
                    file("herdr.sock", 25),
                    file("herdr-client.sock", 25),
                    file("config.toml", 164),
                    file(SERVER_LOG, 286_201),
                    file(SESSION_FILE, 30_972),
                    dir("session-snapshots"),
                ],
            );
            d.insert(live_config().join("session-snapshots"), vec![]);
            d.insert(packages(), vec![dir("standalone")]);
            d.insert(packages().join("standalone"), vec![file("install.lock", 0)]);
        }
        os.files
            .lock()
            .unwrap()
            .insert(live_config().join("config.toml"), "[ui]\n".into());
        *os.spawn_markers.lock().unwrap() = Some((CHILD_PID, CHILD_PID));
        Self {
            os: Arc::new(os),
            live: Arc::new(FakeRunner::default()),
            iso: Arc::new(FakeRunner::default()),
        }
    }

    fn guards(&self) -> Result<Guards, IsolationError> {
        self.guards_with(target(), iso_env(), paths(), vec![])
    }

    fn guards_with(
        &self,
        target: IsolatedTarget,
        env: HerdrEnv,
        paths: LivePaths,
        server_vars: Vec<(String, OsString)>,
    ) -> Result<Guards, IsolationError> {
        let mut g = Guards::new(
            self.os.clone(),
            self.live.clone(),
            self.iso.clone(),
            target,
            &env,
            paths,
            server_vars,
        )?;
        g.timing = Timing {
            marker_wait: Duration::from_millis(20),
            exit_wait: Duration::from_millis(20),
            job_wait: Duration::from_millis(20),
            poll: Duration::from_millis(1),
        };
        Ok(g)
    }

    /// Live status for capture, iso "not running", iso "running", live
    /// status for the post-start capture.
    fn script_happy_start(&self) {
        self.live.push_json(&live_status());
        self.iso.push_json(&iso_status(false, None));
        self.iso.push_json(&iso_status(true, Some(false)));
        self.live.push_json(&live_status());
    }
}

// ---- pure checks ----

#[test]
fn identity_comparison_covers_start_time_and_markers() {
    let base = LiveIdentity {
        api: Marker { pid: 1, nanos: 10 },
        client: Marker { pid: 1, nanos: 11 },
        pid: 1,
        image: LIVE_EXE.into(),
        start_time: 100,
        version: Some("0.9.5".into()),
    };
    assert!(identity_changes(&base, &base.clone()).is_empty());
    let mut same_case = base.clone();
    same_case.image = LIVE_EXE.to_uppercase();
    assert!(identity_changes(&base, &same_case).is_empty());
    // A reused PID with a new start time is a different server.
    let mut restarted = base.clone();
    restarted.start_time = 101;
    assert_eq!(identity_changes(&base, &restarted).len(), 1);
    let mut new_marker = base.clone();
    new_marker.api.nanos = 12;
    assert_eq!(
        identity_changes(&base, &new_marker),
        vec!["api marker changed"]
    );
    let mut other = base.clone();
    other.pid = 2;
    other.client.pid = 2;
    other.version = None;
    assert_eq!(identity_changes(&base, &other).len(), 3);
}

#[test]
fn isolated_builds_by_file_name() {
    assert_eq!(IsolatedBuild::of(BIN), Some(IsolatedBuild::Stock));
    assert_eq!(IsolatedBuild::of(FORK_BIN), Some(IsolatedBuild::Fork));
    assert_eq!(
        IsolatedBuild::of(r"\\?\D:\X\Keitora-Herdr.EXE"),
        Some(IsolatedBuild::Fork)
    );
    for other in [
        r"D:\x\herdr.exe.bak",
        r"D:\x\keitora-herdr-dev.exe",
        r"D:\keitora-herdr.exe\cmd.exe",
        r"D:\x\other.exe",
        "",
    ] {
        assert_eq!(IsolatedBuild::of(other), None, "{other}");
    }
    assert_eq!(IsolatedBuild::Stock.app_dir(), "herdr");
    assert_eq!(IsolatedBuild::Fork.app_dir(), "keitora-herdr");
}

#[test]
fn isolated_config_turns_update_checks_off() {
    assert!(ISOLATED_CONFIG.starts_with("[update]\n"));
    assert!(ISOLATED_CONFIG.contains("version_check = false"));
    assert!(ISOLATED_CONFIG.contains("manifest_check = false"));
}

// ---- guards ----

#[test]
fn guards_accept_the_isolated_layout() {
    let w = World::new();
    let g = w.guards().unwrap();
    assert_eq!(g.target().home, PathBuf::from(HOME));
    assert_eq!(
        g.iso_data_dir(),
        PathBuf::from(HOME).join("config").join("herdr")
    );
}

// The fork is accepted as an isolated binary: same sockets under
// config\herdr, its log under config\keitora-herdr. Any other binary name is
// refused before anything runs.
#[test]
fn guards_accept_the_fork_and_refuse_other_binaries() {
    let w = World::new();
    let fork = target_for(FORK_BIN);
    let g = w
        .guards_with(fork.clone(), iso_env_for(&fork), paths(), vec![])
        .unwrap();
    assert_eq!(
        g.iso_sockets().api,
        PathBuf::from(HOME)
            .join("config")
            .join("herdr")
            .join("herdr.sock")
    );
    assert_eq!(
        g.iso_data_dir(),
        PathBuf::from(HOME).join("config").join("keitora-herdr")
    );
    for bin in [r"D:\scratch\other.exe", r"D:\scratch\keitora-herdr-dev.exe"] {
        let t = IsolatedTarget {
            bin: bin.into(),
            home: HOME.into(),
        };
        let env = iso_env_for(&t);
        assert!(
            matches!(
                w.guards_with(t, env, paths(), vec![]),
                Err(IsolationError::Refused(_))
            ),
            "{bin}"
        );
    }
}

#[test]
fn guards_refuse_the_installed_binary_and_live_homes() {
    let w = World::new();
    let vars = os_vars(&[("USERPROFILE", PROFILE)]);
    let refused = |bin: &str, home: &str| {
        // Build the target without IsolatedTarget's own checks, so these
        // guards are tested on their own.
        let t = IsolatedTarget {
            bin: bin.into(),
            home: home.into(),
        };
        let env = isolated_env(&t, &vars);
        matches!(
            w.guards_with(t, env, paths(), vec![]),
            Err(IsolationError::Refused(_))
        )
    };
    assert!(refused(LIVE_EXE, HOME));
    assert!(refused(&LIVE_EXE.to_uppercase().replace('\\', "/"), HOME));
    assert!(refused(&format!(r"\\?\{LIVE_EXE}"), HOME));
    assert!(refused(r"C:\Users\x\.herdr\copy\herdr.exe", HOME));
    assert!(refused(r"C:\Users\x\.keitora\herdr.exe", HOME));
    // Homes: live ones, ones holding a live home, ones outside the perf root.
    assert!(refused(BIN, r"C:\Users\x\.keitora"));
    assert!(refused(BIN, r"C:\Users\x\.keitora\herdr"));
    assert!(refused(BIN, r"C:\Users\x\.herdr\iso"));
    assert!(refused(BIN, r"C:\Users\x"));
    assert!(refused(BIN, r"C:\"));
    assert!(refused(BIN, PERF));
    assert!(refused(BIN, r"D:\scratch\iso"));
    assert!(refused(BIN, &format!(r"{HOME}\nested")));
    // Not refused: a sibling run, spelled differently.
    assert!(!refused(
        BIN,
        &format!(r"{}\KGP-E5F6G7H8\", PERF.to_uppercase())
    ));
    // Run ids that are short, unprefixed or not plain letters and digits.
    for run in ["r1", "kgp-1234567", "run-12345678", "kgp-1234_5678", "kgp-"] {
        assert!(refused(BIN, &format!(r"{PERF}\{run}")), "{run}");
    }
}

#[test]
fn guards_refuse_a_mismatched_env_and_bad_server_vars() {
    let w = World::new();
    let other = IsolatedTarget {
        bin: BIN.into(),
        home: format!(r"{PERF}\kgp-e5f6g7h8").into(),
    };
    let env = isolated_env(&other, &[]);
    assert!(matches!(
        w.guards_with(target(), env, paths(), vec![]),
        Err(IsolationError::Refused(_))
    ));
    let mut env = iso_env();
    env.set.retain(|(k, _)| k != "HERDR_SOCKET_PATH");
    assert!(matches!(
        w.guards_with(target(), env, paths(), vec![]),
        Err(IsolationError::Refused(_))
    ));
    // A socket pinned at the live one is refused even under the right home.
    let mut env = iso_env();
    for (k, v) in env.set.iter_mut() {
        if k == "HERDR_SOCKET_PATH" {
            *v = SocketPaths::live(&kh()).api.into_os_string();
        }
    }
    assert!(matches!(
        w.guards_with(target(), env, paths(), vec![]),
        Err(IsolationError::Refused(_))
    ));
    assert!(matches!(
        w.guards_with(
            target(),
            iso_env(),
            paths(),
            vec![("HERDR_SESSION".into(), "s".into())]
        ),
        Err(IsolationError::Refused(_))
    ));
}

#[test]
fn capture_live_reads_markers_process_and_status() {
    let w = World::new();
    w.live.push_json(&live_status());
    let id = w.guards().unwrap().capture_live().unwrap();
    assert_eq!(id.pid, LIVE_PID);
    assert_eq!(id.start_time, 5);
    assert_eq!(id.version.as_deref(), Some("0.9.5"));
    assert_eq!(w.live.calls(), vec![vec!["status", "server", "--json"]]);
    // Everything iso was untouched.
    assert!(w.iso.calls().is_empty());
}

#[test]
fn capture_live_refuses_bad_markers_processes_and_status() {
    type Breaker = Box<dyn Fn(&World)>;
    let cases: Vec<Breaker> = vec![
        Box::new(|w| {
            w.os.files
                .lock()
                .unwrap()
                .remove(&SocketPaths::live(&kh()).client);
        }),
        Box::new(|w| {
            w.os.files
                .lock()
                .unwrap()
                .insert(SocketPaths::live(&kh()).client, "1:1".into());
        }),
        Box::new(|w| {
            w.os.processes.lock().unwrap().clear();
        }),
        Box::new(|w| {
            w.os.processes
                .lock()
                .unwrap()
                .get_mut(&LIVE_PID)
                .unwrap()
                .alive = false;
        }),
        Box::new(|w| {
            w.os.processes
                .lock()
                .unwrap()
                .get_mut(&LIVE_PID)
                .unwrap()
                .image = r"C:\Windows\notepad.exe".into();
        }),
    ];
    for (i, break_it) in cases.iter().enumerate() {
        let w = World::new();
        w.live.push_json(&live_status());
        break_it(&w);
        assert!(
            matches!(
                w.guards().unwrap().capture_live(),
                Err(IsolationError::Live(_))
            ),
            "case {i}"
        );
    }
    // Not running, and running on another socket.
    let w = World::new();
    w.live.push_json(r#"{"running":false}"#);
    w.live
        .push_json(r#"{"running":true,"socket":"D:\\elsewhere\\herdr.sock"}"#);
    let g = w.guards().unwrap();
    assert!(matches!(g.capture_live(), Err(IsolationError::Live(_))));
    assert!(matches!(g.capture_live(), Err(IsolationError::Live(_))));
}

#[test]
fn snapshot_walk_is_bounded_and_never_follows_links() {
    let os = FakeOs::default();
    let root = PathBuf::from(r"C:\r");
    let e = |name: &str, is_dir: bool, t: u128| EntryFacts {
        name: name.into(),
        is_dir,
        mtime_ns: Some(t),
        len: None,
    };
    {
        let mut d = os.dirs.lock().unwrap();
        d.insert(
            root.clone(),
            vec![e("b.txt", false, 1), e("A", true, 2), e("link", false, 3)],
        );
        d.insert(root.join("A"), vec![e("deep", true, 4)]);
        d.insert(root.join("A").join("deep"), vec![e("x", false, 5)]);
        // A "link" listed as a file is never descended into.
        d.insert(root.join("link"), vec![e("never", false, 6)]);
    }
    let roots = vec![
        ("R".to_string(), root.clone()),
        ("gone".to_string(), PathBuf::from(r"C:\none")),
    ];
    let snap = take_snapshot(&os, &roots, 2, 100).unwrap();
    let keys: Vec<&str> = snap.entries.keys().map(String::as_str).collect();
    assert_eq!(keys, vec![r"r\a", r"r\a\deep", r"r\b.txt", r"r\link"]);
    assert_eq!(snap.missing_roots, vec!["gone"]);
    assert!(matches!(
        take_snapshot(&os, &roots, 3, 4),
        Err(IsolationError::Snapshot(_))
    ));
    assert_eq!(take_snapshot(&os, &roots, 3, 5).unwrap().entries.len(), 5);
}

#[test]
fn snapshot_diff_reports_adds_removes_and_changes() {
    let mk = |pairs: &[(&str, bool, u128)], missing: &[&str]| Snapshot {
        entries: pairs
            .iter()
            .map(|(k, d, t)| (k.to_string(), (*d, Some(*t))))
            .collect(),
        missing_roots: missing.iter().map(|s| s.to_string()).collect(),
    };
    let a = mk(
        &[("k\\a", false, 1), ("k\\b", false, 1), ("k\\d", true, 1)],
        &["h"],
    );
    assert!(diff_snapshots(&a, &a.clone()).is_empty());
    let b = mk(
        &[("k\\a", false, 2), ("k\\c", false, 1), ("k\\d", false, 1)],
        &[],
    );
    let d = diff_snapshots(&a, &b);
    assert_eq!(d.added, vec!["k\\c", "h"]);
    assert_eq!(d.removed, vec!["k\\b"]);
    assert_eq!(d.modified, vec!["k\\a", "k\\d"]);
    assert!(d.to_string().contains("k\\c"));
}

#[test]
fn pre_checks_need_absent_pipes_and_no_isolated_server() {
    let w = World::new();
    w.live.push_json(&live_status());
    let g = w.guards().unwrap();
    let live = g.capture_live().unwrap();

    w.iso.push_json(&iso_status(false, None));
    assert_eq!(g.pre_checks(&live), Ok(()));

    let client_pipe = g.iso_sockets().pipes()[1].clone();
    for probe in [PipeProbe::Present, PipeProbe::Other(5)] {
        w.os.pipes
            .lock()
            .unwrap()
            .insert(client_pipe.clone(), probe);
        assert_eq!(
            g.pre_checks(&live),
            Err(IsolationError::Pipe {
                name: client_pipe.clone(),
                probe
            })
        );
    }
    w.os.pipes.lock().unwrap().clear();

    w.iso.push_json(&iso_status(true, Some(false)));
    assert!(matches!(
        g.pre_checks(&live),
        Err(IsolationError::AlreadyRunning(_))
    ));
    // Something already running the isolated binary is refused before
    // the isolated status is even asked.
    w.os.image_pids.lock().unwrap().push(9100);
    let calls = w.iso.calls().len();
    assert!(matches!(
        g.pre_checks(&live),
        Err(IsolationError::AlreadyRunning(m)) if m.contains("9100")
    ));
    assert_eq!(w.iso.calls().len(), calls);
    w.os.image_pids.lock().unwrap().clear();
    // A status that resolves to another socket is refused.
    w.iso.push_json(
        r#"{"running":false,"socket":"C:\\Users\\x\\.keitora\\herdr\\config\\herdr\\herdr.sock"}"#,
    );
    assert!(matches!(
        g.pre_checks(&live),
        Err(IsolationError::Verify(_))
    ));
    // The live image being the isolated binary is refused outright.
    let mut odd = live.clone();
    odd.image = BIN.to_lowercase();
    assert!(matches!(
        g.pre_checks(&odd),
        Err(IsolationError::Refused(_))
    ));
}

#[test]
fn prepare_home_needs_a_fresh_home_and_writes_the_config() {
    let w = World::new();
    let g = w.guards().unwrap();
    *w.os.home_state.lock().unwrap() = Some(DirState::NonEmpty);
    assert!(matches!(g.prepare_home(), Err(IsolationError::Home(_))));
    *w.os.home_state.lock().unwrap() = Some(DirState::Empty);
    g.prepare_home().unwrap();
    let cfg = PathBuf::from(HOME)
        .join("config")
        .join("herdr")
        .join("config.toml");
    assert_eq!(
        w.os.files.lock().unwrap().get(&cfg).map(String::as_str),
        Some(ISOLATED_CONFIG)
    );
}

// ---- the whole protocol over fakes ----

#[test]
fn start_verify_and_teardown_happy_path() {
    let w = World::new();
    w.script_happy_start();
    let g = Arc::new(
        w.guards_with(
            target(),
            iso_env(),
            paths(),
            vec![("HERDR_RENDER_PROF".into(), "1".into())],
        )
        .unwrap(),
    );
    let server = g.start().unwrap();
    assert_eq!(server.pid, CHILD_PID);
    assert_eq!(server.live.pid, LIVE_PID);
    // The server was spawned with the isolated socket and the knob, and
    // without the inherited live socket.
    let spawned = w.os.spawned.lock().unwrap().clone();
    assert_eq!(spawned.len(), 1);
    let env: HashMap<_, _> = spawned[0].iter().cloned().collect();
    assert_eq!(env["HERDR_RENDER_PROF"].as_deref(), Some("1"));
    assert!(!env["HERDR_SOCKET_PATH"]
        .as_deref()
        .unwrap()
        .contains(".keitora"));

    // The exit is one message from a thread that waits on the process.
    let exit = server.exit_signal().unwrap();
    std::thread::sleep(Duration::from_millis(20));
    assert!(exit.try_recv().is_err(), "still running");

    // The runner checks the child first, then calls the isolated binary.
    w.iso.push_json(r#"{"result":{"panes":[]}}"#);
    let r = server.runner();
    assert!(r
        .run(&["pane".into(), "list".into()], STATUS_DEADLINE)
        .is_ok());

    // A straggler of the child's running the isolated binary is killed by
    // PID.
    w.os.image_pids.lock().unwrap().push(9001);
    w.os.parents.lock().unwrap().push((9001, CHILD_PID));
    w.os.processes
        .lock()
        .unwrap()
        .insert(9001, iso_proc(CHILD_START + 1));
    w.live.push_json(&live_status());
    let report = server.teardown().unwrap();
    assert_eq!(report.killed, vec![9001]);
    assert!(w.os.proc_state.lock().unwrap().terminated);
    assert_eq!(exit.recv_blocking(), Ok(Some(1)), "the exit arrives once");
    // After teardown the runner refuses: the child is gone.
    assert!(matches!(
        r.run(&["pane".into(), "list".into()], STATUS_DEADLINE),
        Err(HerdrError::Down(_))
    ));
    // Nothing ever asked the live server to start or stop.
    assert!(w
        .live
        .calls()
        .iter()
        .all(|c| c == &vec!["status", "server", "--json"]));
}

#[test]
fn a_marker_pid_mismatch_aborts_and_terminates_the_job() {
    let w = World::new();
    *w.os.spawn_markers.lock().unwrap() = Some((CHILD_PID, 1234));
    w.live.push_json(&live_status());
    w.iso.push_json(&iso_status(false, None));
    w.live.push_json(&live_status()); // teardown's live re-check
    let g = Arc::new(w.guards().unwrap());
    match g.start() {
        Err(IsolationError::Aborted { cause, teardown }) => {
            assert!(matches!(*cause, IsolationError::Marker(_)), "{cause}");
            assert!(teardown.is_empty(), "{teardown:?}");
        }
        Err(e) => panic!("{e}"),
        Ok(_) => panic!("started"),
    }
    assert!(w.os.proc_state.lock().unwrap().terminated);
}

#[test]
fn missing_markers_or_a_detached_daemon_abort() {
    let w = World::new();
    *w.os.spawn_markers.lock().unwrap() = None;
    w.live.push_json(&live_status());
    w.iso.push_json(&iso_status(false, None));
    w.live.push_json(&live_status());
    let err = Arc::new(w.guards().unwrap()).start().err().unwrap();
    assert!(
        matches!(&err, IsolationError::Aborted { cause, .. } if matches!(**cause, IsolationError::Marker(_))),
        "{err}"
    );

    let w = World::new();
    w.live.push_json(&live_status());
    w.iso.push_json(&iso_status(false, None));
    w.iso.push_json(&iso_status(true, Some(true)));
    w.live.push_json(&live_status());
    let err = Arc::new(w.guards().unwrap()).start().err().unwrap();
    assert!(
        matches!(&err, IsolationError::Aborted { cause, .. } if matches!(**cause, IsolationError::Verify(_))),
        "{err}"
    );
    assert!(w.os.proc_state.lock().unwrap().terminated);
}

#[test]
fn a_live_restart_during_start_aborts() {
    // The watchdog "restarts" the live server at spawn: same PID, new
    // start time.
    let mut w = World::new();
    Arc::get_mut(&mut w.os).unwrap().restart_live_on_spawn = true;
    w.live.push_json(&live_status());
    w.iso.push_json(&iso_status(false, None));
    w.iso.push_json(&iso_status(true, Some(false)));
    w.live.push_json(&live_status());
    w.live.push_json(&live_status());
    let g = Arc::new(w.guards().unwrap());
    let err = g.start().err().unwrap();
    match err {
        IsolationError::Aborted { cause, teardown } => {
            assert!(matches!(*cause, IsolationError::LiveChanged(_)), "{cause}");
            // The teardown re-check sees the change too.
            assert!(
                teardown.iter().any(|t| t.contains("start time")),
                "{teardown:?}"
            );
        }
        e => panic!("{e}"),
    }
}

#[test]
fn failures_before_spawn_never_spawn() {
    // Pipe in use.
    let w = World::new();
    w.live.push_json(&live_status());
    let g = Arc::new(w.guards().unwrap());
    w.os.pipes
        .lock()
        .unwrap()
        .insert(g.iso_sockets().pipes()[0].clone(), PipeProbe::Present);
    assert!(matches!(g.start(), Err(IsolationError::Pipe { .. })));
    assert!(w.os.spawned.lock().unwrap().is_empty());
    // Live server down.
    let w = World::new();
    w.live.push_json(r#"{"running":false}"#);
    assert!(matches!(
        Arc::new(w.guards().unwrap()).start(),
        Err(IsolationError::Live(_))
    ));
    assert!(w.os.spawned.lock().unwrap().is_empty());
    assert!(w.iso.calls().is_empty());
}

#[test]
fn a_failed_job_assignment_aborts() {
    let mut w = World::new();
    Arc::get_mut(&mut w.os).unwrap().assign_fails = true;
    w.live.push_json(&live_status());
    w.iso.push_json(&iso_status(false, None));
    assert!(matches!(
        Arc::new(w.guards().unwrap()).start(),
        Err(IsolationError::JobAssign(_))
    ));
}

#[test]
fn teardown_reports_a_stuck_job_shared_state_changes_and_spares_the_live_pid() {
    let w = World::new();
    w.script_happy_start();
    let g = Arc::new(w.guards().unwrap());
    let server = g.start().unwrap();
    {
        let mut s = w.os.proc_state.lock().unwrap();
        s.stubborn = true;
        s.job = vec![CHILD_PID, 7001];
    }
    // The live PID showing the isolated image is never killed.
    w.os.image_pids.lock().unwrap().push(LIVE_PID);
    w.os.files
        .lock()
        .unwrap()
        .insert(live_config().join("config.toml"), "[ui]\nchanged\n".into());
    w.live.push_json(&live_status());
    let issues = match server.teardown() {
        Err(IsolationError::Teardown(i)) => i,
        other => panic!("{other:?}"),
    };
    let all = issues.join("\n");
    assert!(all.contains("did not exit"), "{all}");
    assert!(all.contains("job still holds"), "{all}");
    assert!(all.contains("not killed"), "{all}");
    assert!(all.contains("shared state changed"), "{all}");
    assert!(w.os.killed.lock().unwrap().is_empty());
}

#[test]
fn teardown_kills_only_this_runs_processes() {
    let w = World::new();
    w.script_happy_start();
    let server = Arc::new(w.guards().unwrap()).start().unwrap();
    {
        let mut img = w.os.image_pids.lock().unwrap();
        // 9001: the child's grandchild, through 9000. 9002: in the Job.
        // 9003: someone else's. 9004: a "child" by a reused parent PID,
        // older than the server.
        img.extend([9001, 9002, 9003, 9004]);
    }
    w.os.parents.lock().unwrap().extend([
        (9000, CHILD_PID),
        (9001, 9000),
        (9003, 1),
        (9004, CHILD_PID),
    ]);
    {
        let mut p = w.os.processes.lock().unwrap();
        p.insert(9001, iso_proc(CHILD_START + 5));
        p.insert(9003, iso_proc(CHILD_START + 5));
        p.insert(9004, iso_proc(CHILD_START - 1));
    }
    w.os.proc_state.lock().unwrap().job = vec![CHILD_PID, 9002];
    w.live.push_json(&live_status());
    let issues = match server.teardown() {
        Err(IsolationError::Teardown(i)) => i,
        other => panic!("{other:?}"),
    };
    let mut killed = w.os.killed.lock().unwrap().clone();
    killed.sort_unstable();
    assert_eq!(killed, vec![9001, 9002]);
    let all = issues.join("\n");
    assert!(
        all.contains("pid 9003 runs the isolated binary but is not this run's"),
        "{all}"
    );
    assert!(
        all.contains("pid 9004 runs the isolated binary but is not this run's"),
        "{all}"
    );
    // Only the two that were not ours are left.
    assert!(
        all.contains("still running the isolated binary: [9003, 9004]"),
        "{all}"
    );
}

#[test]
fn descent_follows_parents_and_stops_on_cycles() {
    let parents: BTreeMap<u32, u32> =
        [(3, 2), (2, 1), (5, 4), (6, 7), (7, 6), (8, 8), (9, 0)].into();
    assert!(descends_from(3, 1, &parents));
    assert!(descends_from(2, 1, &parents));
    assert!(!descends_from(1, 1, &parents));
    assert!(!descends_from(5, 1, &parents));
    assert!(!descends_from(6, 1, &parents));
    assert!(!descends_from(8, 1, &parents));
    assert!(!descends_from(9, 1, &parents));
    assert!(!descends_from(42, 1, &parents));
}

#[test]
fn run_ids_are_distinctive_and_matched_as_whole_components() {
    assert!(is_run_id(RUN));
    assert!(is_run_id("KGP-ABCDEF12"));
    assert!(is_run_id("kgp-0123456789abcdef"));
    for bad in [
        "",
        "kgp-",
        "kgp-1234567",
        "r1",
        "xkgp-12345678",
        "kgp-1234 5678",
        "kgp-\u{e9}1234567",
    ] {
        assert!(!is_run_id(bad), "{bad:?}");
    }
    let a = new_run_id();
    assert!(is_run_id(&a), "{a}");
    assert_eq!(a.len(), RUN_PREFIX.len() + 16);

    assert!(names_run(RUN, RUN));
    assert!(names_run("KGP-A1B2C3D4.lock", RUN));
    assert!(names_run("snap-kgp-a1b2c3d4-x.json", RUN));
    assert!(names_run("x.kgp-a1b2c3d4", RUN));
    assert!(names_run("\u{e9}-kgp-a1b2c3d4", RUN));
    assert!(!names_run("\u{e9}", RUN));
    assert!(names_run("{e9}-kgp-a1b2c3d4", RUN));
    assert!(!names_run("kgp-a1b2c3d4e", RUN));
    assert!(!names_run("xkgp-a1b2c3d4", RUN));
    assert!(!names_run("kgp-a1b2c3d", RUN));
    assert!(!names_run("anything", ""));
    // A first glued match does not hide a later whole one.
    assert!(names_run("kgp-a1b2c3d4x-kgp-a1b2c3d4", RUN));
}

#[test]
fn dropping_a_server_terminates_its_job() {
    let w = World::new();
    w.script_happy_start();
    let server = Arc::new(w.guards().unwrap()).start().unwrap();
    drop(server);
    assert!(w.os.proc_state.lock().unwrap().terminated);
}
// ---- targeted shared state, evidence and leaks ----

#[test]
fn shared_state_compares_markers_config_and_packages_only() {
    let w = World::new();
    let g = w.guards().unwrap();
    let before = g.shared_state().unwrap();
    assert_eq!(before.api_marker.as_deref(), Some("4242:999"));
    assert!(before.config_hash.is_some());
    assert_eq!(before.packages.entries.len(), 2);
    // Live logs, session files and snapshots may change freely.
    {
        let mut d = w.os.dirs.lock().unwrap();
        let cfg = d.get_mut(&live_config()).unwrap();
        cfg.iter_mut().for_each(|e| e.mtime_ns = Some(99));
        cfg.push(file("herdr-server.log.1", 5));
    }
    assert!(shared_state_changes(&before, &g.shared_state().unwrap()).is_empty());

    type Breaker = Box<dyn Fn(&World)>;
    let cases: Vec<(&str, Breaker)> = vec![
        (
            "api marker",
            Box::new(|w| {
                w.os.files
                    .lock()
                    .unwrap()
                    .insert(SocketPaths::live(&kh()).api, "4242:1000".into());
            }),
        ),
        (
            "client marker",
            Box::new(|w| {
                w.os.files
                    .lock()
                    .unwrap()
                    .remove(&SocketPaths::live(&kh()).client);
            }),
        ),
        (
            "config.toml",
            Box::new(|w| {
                w.os.files
                    .lock()
                    .unwrap()
                    .insert(live_config().join("config.toml"), "[ui]\nx=1\n".into());
            }),
        ),
        (
            "packages",
            Box::new(|w| {
                w.os.dirs
                    .lock()
                    .unwrap()
                    .get_mut(&packages().join("standalone"))
                    .unwrap()[0]
                    .mtime_ns = Some(2);
            }),
        ),
        (
            "packages",
            Box::new(|w| {
                let mut d = w.os.dirs.lock().unwrap();
                d.get_mut(&packages().join("standalone"))
                    .unwrap()
                    .push(dir("releases"));
                d.insert(packages().join("standalone").join("releases"), vec![]);
            }),
        ),
    ];
    for (what, break_it) in cases {
        let w = World::new();
        let g = w.guards().unwrap();
        let before = g.shared_state().unwrap();
        break_it(&w);
        let changes = shared_state_changes(&before, &g.shared_state().unwrap());
        assert_eq!(changes.len(), 1, "{what}: {changes:?}");
        assert!(changes[0].contains(what), "{what}: {changes:?}");
    }
}

#[test]
fn evidence_needs_both_markers_and_the_server_log() {
    let iso = SocketPaths::isolated(&iso_env()).unwrap();
    let all = vec![
        file("herdr.sock", 25),
        file("HERDR-CLIENT.SOCK", 25),
        file(SERVER_LOG, 10),
        file(SESSION_FILE, 10),
    ];
    assert_eq!(
        isolated_evidence(&all, &all, &iso).unwrap(),
        vec!["herdr.sock", "herdr-client.sock", SERVER_LOG, SESSION_FILE]
    );
    assert_eq!(
        isolated_evidence(&all[..3], &all[..3], &iso).unwrap().len(),
        3
    );
    for missing in 0..3 {
        let mut some = all.clone();
        some.remove(missing);
        assert!(matches!(
            isolated_evidence(&some, &some, &iso),
            Err(IsolationError::Evidence(_))
        ));
    }
    // A directory with the log's name is not the log.
    let mut odd = all[..2].to_vec();
    odd.push(dir(SERVER_LOG));
    assert!(isolated_evidence(&odd, &odd, &iso).is_err());
    // Split dirs (the fork): the markers must be in the socket dir and the
    // log in the server's own config dir; neither stands in for the other.
    let markers = all[..2].to_vec();
    let logs = all[2..].to_vec();
    assert_eq!(
        isolated_evidence(&markers, &logs, &iso).unwrap(),
        vec!["herdr.sock", "herdr-client.sock", SERVER_LOG, SESSION_FILE]
    );
    assert!(isolated_evidence(&all, &markers, &iso).is_err());
    assert!(isolated_evidence(&logs, &all, &iso).is_err());
}

#[test]
fn leaks_are_run_ids_or_the_isolated_marker_in_the_live_config_dir() {
    let w = World::new();
    let iso = Marker {
        pid: CHILD_PID,
        nanos: 111,
    };
    let check = || live_leaks(w.os.as_ref(), &live_config(), RUN, Some(iso));
    assert_eq!(check().unwrap(), Vec::<String>::new());
    // The live markers hold the live PID, never a leak.
    {
        let mut d = w.os.dirs.lock().unwrap();
        d.get_mut(&live_config().join("session-snapshots"))
            .unwrap()
            .push(file("snap-KGP-A1B2C3D4-x.json", 4000));
        // Only whole components count: a longer id, or one glued to
        // other letters, is not this run.
        d.get_mut(&live_config().join("session-snapshots"))
            .unwrap()
            .push(file("snap-kgp-a1b2c3d4e.json", 4000));
        d.get_mut(&live_config().join("session-snapshots"))
            .unwrap()
            .push(file("xkgp-a1b2c3d4.json", 4000));
        d.get_mut(&live_config())
            .unwrap()
            .push(file("stray.sock", 20));
    }
    w.os.files.lock().unwrap().insert(
        live_config().join("stray.sock"),
        format!("{CHILD_PID}:111\n"),
    );
    let leaks = check().unwrap();
    assert_eq!(leaks.len(), 2, "{leaks:?}");
    assert!(leaks.iter().any(|l| l.contains("snap-KGP-A1B2C3D4-x.json")));
    assert!(leaks.iter().any(|l| l.contains("stray.sock")));
    // Without a marker only names count; big files are never read.
    assert_eq!(
        live_leaks(w.os.as_ref(), &live_config(), RUN, None)
            .unwrap()
            .len(),
        1
    );
    w.os.dirs
        .lock()
        .unwrap()
        .get_mut(&live_config())
        .unwrap()
        .iter_mut()
        .filter(|e| e.name == "stray.sock")
        .for_each(|e| e.len = Some(LEAK_READ_MAX + 1));
    assert_eq!(check().unwrap().len(), 1);
    // A missing live config dir fails closed.
    assert!(matches!(
        live_leaks(w.os.as_ref(), Path::new(r"C:\none"), RUN, None),
        Err(IsolationError::Snapshot(_))
    ));
}

// The whole protocol with the fork as the isolated binary: it starts, its
// evidence is the markers in config\herdr and the log in config\keitora-herdr,
// and it tears down clean. The live server is still the stock herdr.exe.
#[test]
fn the_fork_starts_verifies_and_tears_down() {
    let mut w = World::new();
    Arc::get_mut(&mut w.os).unwrap().fork = true;
    w.script_happy_start();
    let fork = target_for(FORK_BIN);
    let g = Arc::new(
        w.guards_with(fork.clone(), iso_env_for(&fork), paths(), vec![])
            .unwrap(),
    );
    let server = g.start().unwrap();
    assert_eq!(
        server.start_report.as_ref().unwrap().evidence,
        vec!["herdr.sock", "herdr-client.sock", SERVER_LOG]
    );
    assert_eq!(server.live.image, LIVE_EXE);
    w.live.push_json(&live_status());
    let report = server.teardown().unwrap();
    assert_eq!(
        report.evidence,
        vec!["herdr.sock", "herdr-client.sock", SERVER_LOG]
    );
    assert_eq!((report.live_changes, report.live_leaks), (0, 0));
}

// A fork whose log shows up only where a stock server writes it has not
// proven it writes into its own config dir: the start aborts.
#[test]
fn a_fork_with_its_log_in_the_stock_place_aborts() {
    let mut w = World::new();
    {
        let os = Arc::get_mut(&mut w.os).unwrap();
        os.fork = true;
        os.log_dir_override = Some(PathBuf::from(HOME).join("config").join("herdr"));
    }
    w.script_happy_start();
    w.live.push_json(&live_status()); // teardown's live re-check
    let fork = target_for(FORK_BIN);
    let g = Arc::new(
        w.guards_with(fork.clone(), iso_env_for(&fork), paths(), vec![])
            .unwrap(),
    );
    let err = g.start().err().unwrap();
    assert!(
        matches!(&err, IsolationError::Aborted { cause, .. } if matches!(**cause, IsolationError::Evidence(_))),
        "{err}"
    );
    assert!(w.os.proc_state.lock().unwrap().terminated);
}

// With the fork isolated, a live server that runs the fork's image is still
// refused: accepting the fork on the isolated side never widens the live
// identity.
#[test]
fn the_live_server_must_stay_stock_herdr_with_a_fork_isolated() {
    let mut w = World::new();
    Arc::get_mut(&mut w.os).unwrap().fork = true;
    let fork = target_for(FORK_BIN);
    let g = w
        .guards_with(fork.clone(), iso_env_for(&fork), paths(), vec![])
        .unwrap();
    w.live.push_json(&live_status());
    assert!(g.capture_live().is_ok());
    let live_fork = PathBuf::from(PROFILE)
        .join(".herdr")
        .join("bin")
        .join(FORK_IMAGE);
    w.os.processes
        .lock()
        .unwrap()
        .get_mut(&LIVE_PID)
        .unwrap()
        .image = live_fork.to_string_lossy().into_owned();
    w.live.push_json(&live_status());
    assert!(matches!(g.capture_live(), Err(IsolationError::Live(_))));
}

#[test]
fn a_server_without_its_own_log_aborts() {
    let mut w = World::new();
    Arc::get_mut(&mut w.os).unwrap().no_server_log = true;
    w.script_happy_start();
    w.live.push_json(&live_status()); // teardown's live re-check
    let err = Arc::new(w.guards().unwrap()).start().err().unwrap();
    assert!(
        matches!(&err, IsolationError::Aborted { cause, .. } if matches!(**cause, IsolationError::Evidence(_))),
        "{err}"
    );
    assert!(w.os.proc_state.lock().unwrap().terminated);
}

#[test]
fn a_leak_into_the_live_config_dir_fails_verify_and_teardown() {
    let w = World::new();
    w.script_happy_start();
    let g = Arc::new(w.guards().unwrap());
    let server = g.start().unwrap();
    assert_eq!(
        server.start_report.as_ref().unwrap().evidence,
        vec!["herdr.sock", "herdr-client.sock", SERVER_LOG]
    );
    assert_eq!(server.marker().map(|m| m.pid), Some(CHILD_PID));
    w.os.dirs
        .lock()
        .unwrap()
        .get_mut(&live_config())
        .unwrap()
        .push(file(&format!("{RUN}.lock"), 0));
    w.live.push_json(&live_status());
    match server.teardown() {
        Err(IsolationError::Teardown(issues)) => {
            assert!(
                issues.iter().any(|i| i.contains(&format!("{RUN}.lock"))),
                "{issues:?}"
            )
        }
        other => panic!("{other:?}"),
    }
    // A leak present before start refuses to start at all.
    let w = World::new();
    w.live.push_json(&live_status());
    w.os.dirs
        .lock()
        .unwrap()
        .get_mut(&live_config())
        .unwrap()
        .push(file(RUN, 0));
    assert!(matches!(
        Arc::new(w.guards().unwrap()).start(),
        Err(IsolationError::Leak(_))
    ));
    assert!(w.os.spawned.lock().unwrap().is_empty());
}

#[test]
fn an_isolated_server_reports_its_job_s_cpu() {
    let b = CpuSample {
        process: 30_000,
        job: 70_000,
    };
    let w = World::new();
    w.script_happy_start();
    let server = Arc::new(w.guards().unwrap()).start().unwrap();
    w.os.proc_state.lock().unwrap().cpu = b;
    assert_eq!(server.cpu().unwrap(), b);
}
