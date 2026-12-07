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
/// The app's managed keitora-herdr server.
const MANAGED_PID: u32 = 5151;
const MANAGED_HOME: &str = r"C:\Users\x\AppData\Local\com.keitora.dispatch\live-herdr\herdr";
const MANAGED_EXE: &str = r"C:\Program Files\Keitora\herdr\keitora-herdr.exe";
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

/// The managed server's paths, as the app's Run settings name them.
fn managed_paths() -> ServerPaths {
    ServerPaths::new(
        &keitora_live::server::platform::WindowsRules,
        &keitora_core::run::ServerSettings::for_tests(MANAGED_EXE.into(), MANAGED_HOME.into()),
    )
}

/// A managed server whose paths are `edit`ed from the default ones.
fn managed_with(edit: impl FnOnce(&mut ServerPaths)) -> ServerPaths {
    let mut paths = managed_paths();
    edit(&mut paths);
    paths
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
    /// What happens to the managed server when the isolated one is spawned.
    managed_on_spawn: Option<ManagedChange>,
    /// Directories whose listing fails with this error (anything but a plain miss).
    list_errors: Mutex<HashMap<PathBuf, io::ErrorKind>>,
}

/// A managed server's change during a run.
#[derive(Clone, Copy, Debug)]
enum ManagedChange {
    /// Same PID, a new start time (a restart onto a reused PID).
    Restart,
    /// It starts: markers and a process show up.
    Appear,
    /// It ends: its markers are removed.
    Go,
}

/// The managed server's markers and process, written into `os`.
fn put_managed(os: &FakeOs) {
    let m = managed_paths();
    {
        let mut f = os.files.lock().unwrap();
        f.insert(m.api_socket.clone(), format!("{MANAGED_PID}:888"));
        f.insert(m.client_socket.clone(), format!("{MANAGED_PID}:888"));
    }
    os.processes.lock().unwrap().insert(
        MANAGED_PID,
        ProcessFacts {
            alive: true,
            image: MANAGED_EXE.into(),
            start_time: 7,
            uid: None,
        },
    );
    os.dirs.lock().unwrap().insert(
        m.app_dir(),
        vec![
            file("herdr.sock", 25),
            file("herdr-client.sock", 25),
            file("config.toml", 40),
        ],
    );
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
        if let Some(kind) = self.list_errors.lock().unwrap().get(path) {
            return Err(io::Error::from(*kind));
        }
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
        match self.managed_on_spawn {
            Some(ManagedChange::Restart) => {
                if let Some(p) = self.processes.lock().unwrap().get_mut(&MANAGED_PID) {
                    p.start_time += 1;
                }
            }
            Some(ManagedChange::Appear) => put_managed(self),
            Some(ManagedChange::Go) => {
                let m = managed_paths();
                let mut f = self.files.lock().unwrap();
                f.remove(&m.api_socket);
                f.remove(&m.client_socket);
            }
            None => {}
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
        live_exe: Some(LIVE_EXE.into()),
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
    /// The managed server the guards protect (`None`: none could be named).
    managed: Option<ServerPaths>,
    /// Whether a stock herdr is installed to read the stock server with.
    stock_runner: bool,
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
            managed: None,
            stock_runner: true,
        }
    }

    /// The world with the app's managed server running (markers, a fork-image process,
    /// its config folder) and protected by the guards.
    fn with_managed(mut self) -> Self {
        put_managed(&self.os);
        self.managed = Some(managed_paths());
        self
    }

    /// The world with no stock herdr at all: no installed binary, no markers, no stock
    /// config folder or packages.
    fn without_stock(mut self) -> Self {
        let live = SocketPaths::live(&kh());
        {
            let mut f = self.os.files.lock().unwrap();
            f.remove(&live.api);
            f.remove(&live.client);
            f.remove(&live_config().join("config.toml"));
        }
        {
            let mut d = self.os.dirs.lock().unwrap();
            d.remove(&live_config());
            d.remove(&live_config().join("session-snapshots"));
            d.remove(&packages());
            d.remove(&packages().join("standalone"));
        }
        self.os.processes.lock().unwrap().remove(&LIVE_PID);
        self.stock_runner = false;
        self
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
            self.stock_runner
                .then(|| self.live.clone() as Arc<dyn Runner>),
            self.iso.clone(),
            target,
            &env,
            paths,
            server_vars,
            self.managed.clone(),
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
    other.api.pid = 2;
    other.client.pid = 2;
    other.version = None;
    // The PID is the markers': both markers changed, and the version.
    assert_eq!(
        identity_changes(&base, &other),
        vec![
            "pid 1 -> 2",
            "api marker changed",
            "client marker changed",
            "version Some(\"0.9.5\") -> None"
        ]
    );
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
    let servers = w.guards().unwrap().capture_live().unwrap();
    assert_eq!(servers.managed, None);
    let id = servers.stock.unwrap();
    assert_eq!(id.pid(), LIVE_PID);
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
        // Only one marker.
        Box::new(|w| {
            w.os.files
                .lock()
                .unwrap()
                .remove(&SocketPaths::live(&kh()).client);
        }),
        // Markers naming different PIDs.
        Box::new(|w| {
            w.os.files
                .lock()
                .unwrap()
                .insert(SocketPaths::live(&kh()).client, "1:1".into());
        }),
        // A malformed marker.
        Box::new(|w| {
            w.os.files
                .lock()
                .unwrap()
                .insert(SocketPaths::live(&kh()).api, "not a marker".into());
        }),
        // Another image behind the marker.
        Box::new(|w| {
            w.os.processes
                .lock()
                .unwrap()
                .get_mut(&LIVE_PID)
                .unwrap()
                .image = r"C:\Windows\notepad.exe".into();
        }),
        // A process started after its marker was written (a reused PID) while the live
        // pipe is there.
        Box::new(|w| {
            set_pipe(w, &SocketPaths::live(&kh()).api, PipeProbe::Present);
            w.os.processes
                .lock()
                .unwrap()
                .get_mut(&LIVE_PID)
                .unwrap()
                .start_time = FILETIME_UNIX_EPOCH + 1_000;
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
    // A marker whose PID has exited, or can't be read while the live pipe is absent, is
    // stale: no stock server, and no herdr call.
    let stale: Vec<Breaker> = vec![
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
    ];
    for (i, break_it) in stale.iter().enumerate() {
        let w = World::new();
        break_it(&w);
        let servers = w.guards().unwrap().capture_live().unwrap();
        assert_eq!(servers.stock, None, "stale case {i}");
        assert!(w.live.calls().is_empty(), "stale case {i}");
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

/// What a probe of the pipe `socket` is served on says in `w`.
fn set_pipe(w: &World, socket: &Path, probe: PipeProbe) {
    w.os.pipes.lock().unwrap().insert(pipe_name(socket), probe);
}

/// The slot's marker PID made unreadable (`None` from the process seam), or reused by
/// another program (started after its marker, another image).
#[derive(Clone, Copy, Debug)]
enum Leftover {
    Unopenable,
    Reused,
}

fn spoil_pid(w: &World, pid: u32, how: Leftover) {
    let mut procs = w.os.processes.lock().unwrap();
    match how {
        Leftover::Unopenable => {
            procs.remove(&pid);
        }
        Leftover::Reused => {
            let p = procs.get_mut(&pid).unwrap();
            p.start_time = FILETIME_UNIX_EPOCH + 1_000_000_000;
            p.image = r"C:\x\notepad.exe".into();
        }
    }
}

// A marker PID that can't be opened (an elevated server, another session's) is not taken
// for a dead one: the server's API pipe decides. Present or unprobeable refuses; absent is
// a stale marker. A reused PID is judged the same way, before its image.
#[test]
fn an_unreadable_or_reused_stock_pid_is_stale_only_while_its_pipe_is_absent() {
    let api = SocketPaths::live(&kh()).api;
    for how in [Leftover::Unopenable, Leftover::Reused] {
        for probe in [PipeProbe::Present, PipeProbe::Other(5)] {
            let w = World::new();
            spoil_pid(&w, LIVE_PID, how);
            set_pipe(&w, &api, probe);
            let g = Arc::new(w.guards().unwrap());
            let e = g.capture_live().expect_err("refused");
            let IsolationError::Live(m) = &e else {
                panic!("{how:?} {probe:?}: {e:?}");
            };
            assert!(m.contains(&LIVE_PID.to_string()), "{how:?} {probe:?}: {m}");
            if matches!(how, Leftover::Unopenable) {
                assert!(m.contains("cannot be opened"), "{m}");
            }
            assert!(matches!(g.start(), Err(IsolationError::Live(_))));
            assert!(w.os.spawned.lock().unwrap().is_empty());
            assert!(w.live.calls().is_empty(), "{how:?} {probe:?}");
        }
        let w = World::new();
        spoil_pid(&w, LIVE_PID, how);
        set_pipe(&w, &api, PipeProbe::Absent);
        let servers = w.guards().unwrap().capture_live().unwrap();
        assert_eq!(servers.stock, None, "{how:?}");
        assert!(w.live.calls().is_empty(), "{how:?}");
    }
}

#[test]
fn an_unreadable_or_reused_managed_pid_is_stale_only_while_its_pipe_is_absent() {
    let api = managed_paths().api_socket;
    for how in [Leftover::Unopenable, Leftover::Reused] {
        let w = World::new().with_managed();
        spoil_pid(&w, MANAGED_PID, how);
        set_pipe(&w, &api, PipeProbe::Present);
        w.live.push_json(&live_status());
        let e = w.guards().unwrap().capture_live().expect_err("refused");
        assert!(
            matches!(&e, IsolationError::Live(m) if m.contains("managed") && m.contains(&MANAGED_PID.to_string())),
            "{how:?}: {e:?}"
        );
        let w = World::new().with_managed();
        spoil_pid(&w, MANAGED_PID, how);
        w.live.push_json(&live_status());
        let servers = w.guards().unwrap().capture_live().unwrap();
        assert_eq!(servers.managed, None, "{how:?}");
        assert!(servers.stock.is_some(), "{how:?}");
    }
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
    odd.stock.as_mut().unwrap().image = BIN.to_lowercase();
    assert!(matches!(
        g.pre_checks(&odd),
        Err(IsolationError::Refused(_))
    ));
    // So is the managed server's image.
    let mut odd = live.clone();
    odd.managed = Some(LiveIdentity {
        api: Marker {
            pid: MANAGED_PID,
            nanos: 888,
        },
        client: Marker {
            pid: MANAGED_PID,
            nanos: 888,
        },
        image: BIN.to_uppercase(),
        start_time: 7,
        version: None,
    });
    assert!(matches!(
        g.pre_checks(&odd),
        Err(IsolationError::Refused(m)) if m.contains("managed")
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
    assert_eq!(server.live.stock.as_ref().map(|l| l.pid()), Some(LIVE_PID));
    assert_eq!(server.live.managed, None);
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
            match &*cause {
                IsolationError::LiveChanged(c) => {
                    assert_eq!(c, &vec!["stock: start time 5 -> 6".to_string()])
                }
                other => panic!("{other}"),
            }
            // The teardown re-check sees the change too.
            assert!(
                teardown.iter().any(|t| t.contains("stock: start time")),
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
    assert_eq!(server.live.stock.as_ref().unwrap().image, LIVE_EXE);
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

// Each live slot takes only its own build: a stock marker whose process runs the fork's
// image fails closed, and so does a managed marker whose process runs a stock herdr.
// Accepting the fork on the isolated side never widens either live identity.
#[test]
fn a_stock_marker_must_name_stock_herdr_and_a_managed_marker_the_fork() {
    let mut w = World::new().with_managed();
    Arc::get_mut(&mut w.os).unwrap().fork = true;
    let fork = target_for(FORK_BIN);
    let g = w
        .guards_with(fork.clone(), iso_env_for(&fork), paths(), vec![])
        .unwrap();
    w.live.push_json(&live_status());
    let servers = g.capture_live().unwrap();
    assert!(servers.stock.is_some() && servers.managed.is_some());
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

    let w = World::new().with_managed();
    let g = w.guards().unwrap();
    w.os.processes
        .lock()
        .unwrap()
        .get_mut(&MANAGED_PID)
        .unwrap()
        .image = LIVE_EXE.into();
    w.live.push_json(&live_status());
    assert!(matches!(
        g.capture_live(),
        Err(IsolationError::Live(m)) if m.contains("managed")
    ));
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

// ---- two optional live servers ----

// With no stock herdr installed or running there is no stock server to read: nothing calls
// a stock binary, and a whole run starts and tears down clean.
#[test]
fn a_world_with_no_stock_herdr_captures_no_stock_server() {
    let w = World::new().without_stock();
    let g = w.guards().unwrap();
    assert_eq!(g.capture_live().unwrap(), LiveServers::default());
    assert!(w.live.calls().is_empty());

    let w = World::new().without_stock();
    w.iso.push_json(&iso_status(false, None));
    w.iso.push_json(&iso_status(true, Some(false)));
    let server = Arc::new(w.guards().unwrap()).start().unwrap();
    assert_eq!(server.live, LiveServers::default());
    let report = server.teardown().unwrap();
    assert_eq!(
        (
            report.live_changes,
            report.shared_state_changes,
            report.live_leaks
        ),
        (0, 0, 0)
    );
    assert!(w.live.calls().is_empty());
}

// The session's stock pane list follows the guards' own capture, taken after the start: a
// stock server they recorded gets its pane list read; none recorded gets no call at all,
// whatever else is installed; a recorded one with no binary to read it fails closed.
#[test]
fn the_stock_pane_list_follows_the_guards_capture() {
    let w = World::new();
    w.script_happy_start();
    let server = Arc::new(w.guards().unwrap()).start().unwrap();
    let stock = server.live.stock.clone();
    assert!(stock.is_some());
    w.live.push_json(
        r#"{"result":{"panes":[{"workspace_id":"w1","pane_id":"p1","terminal_id":"t1","cwd":"D:\\repos\\proj"}]}}"#,
    );
    let runner = Some(w.live.clone() as Arc<dyn Runner>);
    let (_, panes) = stock_panes(stock.as_ref(), runner).unwrap().unwrap();
    assert_eq!(panes.len(), 1);
    assert_eq!(w.live.calls().last().unwrap(), &vec!["pane", "list"]);
    assert!(matches!(
        stock_panes(stock.as_ref(), None),
        Err(IsolationError::Live(m)) if m == STOCK_UNREADABLE
    ));
    w.live.push_json(&live_status());
    server.teardown().unwrap();

    let w = World::new().without_stock();
    w.iso.push_json(&iso_status(false, None));
    w.iso.push_json(&iso_status(true, Some(false)));
    let server = Arc::new(w.guards().unwrap()).start().unwrap();
    let runner = Some(w.live.clone() as Arc<dyn Runner>);
    assert!(stock_panes(server.live.stock.as_ref(), runner)
        .unwrap()
        .is_none());
    assert!(w.live.calls().is_empty());
    server.teardown().unwrap();
}

// Stock markers naming a live herdr.exe with no installed binary to read it: fail closed,
// before anything is spawned.
#[test]
fn stock_markers_with_no_herdr_binary_fail_closed() {
    let mut w = World::new();
    w.stock_runner = false;
    let g = w.guards().unwrap();
    assert!(matches!(
        g.capture_live(),
        Err(IsolationError::Live(m)) if m.contains("no herdr binary")
    ));
    assert!(matches!(Arc::new(g).start(), Err(IsolationError::Live(_))));
    assert!(w.os.spawned.lock().unwrap().is_empty());
    assert!(w.iso.calls().is_empty());
}

// The managed server is known from its markers and its process alone: no herdr call is
// ever made for it, with or without a stock server beside it.
#[test]
fn a_managed_server_is_recorded_from_markers_and_process_only() {
    let w = World::new().with_managed();
    w.live.push_json(&live_status());
    let servers = w.guards().unwrap().capture_live().unwrap();
    let m = servers.managed.unwrap();
    assert_eq!(m.pid(), MANAGED_PID);
    assert_eq!(m.image, MANAGED_EXE);
    assert_eq!(m.start_time, 7);
    assert_eq!(m.version, None);
    assert_eq!(
        m.api,
        Marker {
            pid: MANAGED_PID,
            nanos: 888
        }
    );
    // The one live call is the stock server's status.
    assert_eq!(w.live.calls(), vec![vec!["status", "server", "--json"]]);
    assert!(w.iso.calls().is_empty());

    let w = World::new().without_stock().with_managed();
    let servers = w.guards().unwrap().capture_live().unwrap();
    assert_eq!(servers.stock, None);
    assert_eq!(servers.managed.map(|m| m.pid()), Some(MANAGED_PID));
    assert!(w.live.calls().is_empty());

    // Its markers' rules are the stock ones: stale is none, doubtful fails closed.
    let w = World::new().without_stock().with_managed();
    w.os.processes
        .lock()
        .unwrap()
        .get_mut(&MANAGED_PID)
        .unwrap()
        .alive = false;
    assert_eq!(w.guards().unwrap().capture_live().unwrap().managed, None);
    type Breaker = Box<dyn Fn(&World)>;
    let cases: Vec<Breaker> = vec![
        Box::new(|w| {
            w.os.files
                .lock()
                .unwrap()
                .remove(&managed_paths().client_socket);
        }),
        Box::new(|w| {
            w.os.files
                .lock()
                .unwrap()
                .insert(managed_paths().client_socket, "1:888".into());
        }),
        // A reused PID while the managed pipe is there.
        Box::new(|w| {
            set_pipe(w, &managed_paths().api_socket, PipeProbe::Present);
            w.os.processes
                .lock()
                .unwrap()
                .get_mut(&MANAGED_PID)
                .unwrap()
                .start_time = FILETIME_UNIX_EPOCH + 1_000;
        }),
    ];
    for (i, break_it) in cases.iter().enumerate() {
        let w = World::new().without_stock().with_managed();
        break_it(&w);
        assert!(
            matches!(
                w.guards().unwrap().capture_live(),
                Err(IsolationError::Live(_))
            ),
            "case {i}"
        );
    }
}

// A managed server that restarts, starts or ends while the private server starts is a
// change: the start aborts, and its teardown sees the change too.
#[test]
fn a_managed_server_that_restarts_or_appears_or_goes_fails_verify_and_teardown() {
    for (change, want) in [
        (ManagedChange::Restart, "managed: start time 7 -> 8"),
        (ManagedChange::Appear, "managed: appeared during the run"),
        (ManagedChange::Go, "managed: gone"),
    ] {
        let mut w = World::new();
        Arc::get_mut(&mut w.os).unwrap().managed_on_spawn = Some(change);
        w = match change {
            // Not running at the start, but protected.
            ManagedChange::Appear => {
                w.managed = Some(managed_paths());
                w
            }
            _ => w.with_managed(),
        };
        w.script_happy_start();
        w.live.push_json(&live_status()); // teardown's live re-check
        let err = Arc::new(w.guards().unwrap()).start().err().unwrap();
        match err {
            IsolationError::Aborted { cause, teardown } => {
                match &*cause {
                    IsolationError::LiveChanged(c) => {
                        assert!(c.iter().any(|l| l == want), "{change:?}: {c:?}")
                    }
                    other => panic!("{change:?}: {other}"),
                }
                assert!(
                    teardown.iter().any(|t| t.contains(want)),
                    "{change:?}: {teardown:?}"
                );
            }
            e => panic!("{change:?}: {e}"),
        }
        assert!(w.os.proc_state.lock().unwrap().terminated, "{change:?}");
    }
}

#[test]
fn servers_changes_names_the_slot() {
    let id = |pid: u32, start_time: u64| LiveIdentity {
        api: Marker { pid, nanos: 10 },
        client: Marker { pid, nanos: 10 },
        image: LIVE_EXE.into(),
        start_time,
        version: None,
    };
    let none = LiveServers::default();
    assert!(servers_changes(&none, &none).is_empty());
    let both = LiveServers {
        stock: Some(id(1, 5)),
        managed: Some(id(2, 7)),
    };
    assert!(servers_changes(&both, &both.clone()).is_empty());
    let mut restarted = both.clone();
    restarted.managed = Some(id(2, 8));
    assert_eq!(
        servers_changes(&both, &restarted),
        vec!["managed: start time 7 -> 8"]
    );
    let mut stock_moved = both.clone();
    stock_moved.stock = Some(id(3, 5));
    let c = servers_changes(&both, &stock_moved);
    assert!(
        !c.is_empty() && c.iter().all(|l| l.starts_with("stock: ")),
        "{c:?}"
    );
    assert_eq!(
        servers_changes(&none, &both),
        vec![
            "stock: appeared during the run",
            "managed: appeared during the run"
        ]
    );
    assert_eq!(
        servers_changes(&both, &none),
        vec!["stock: gone", "managed: gone"]
    );
}

#[test]
fn an_isolated_pipe_equal_to_the_managed_pipe_is_refused() {
    let iso = SocketPaths::isolated(&iso_env()).unwrap();
    for m in [
        managed_with(|p| p.api_socket = iso.api.clone()),
        // Pipe names are case-insensitive.
        managed_with(|p| {
            p.client_socket = PathBuf::from(iso.client.to_string_lossy().to_uppercase())
        }),
        managed_with(|p| p.api_socket = iso.client.clone()),
    ] {
        let mut w = World::new();
        w.managed = Some(m);
        assert!(
            matches!(w.guards(), Err(IsolationError::Refused(e)) if e.contains("managed")),
            "{:?}",
            w.managed
        );
    }
    // The default managed paths are nowhere near the private ones.
    assert!(World::new().with_managed().guards().is_ok());
}

#[test]
fn a_private_home_or_bin_under_the_managed_home_is_refused() {
    for m in [
        // The private home lies under (or is) the managed home.
        managed_with(|p| p.home = PERF.into()),
        managed_with(|p| p.home = HOME.into()),
        // The private binary lies under the managed home.
        managed_with(|p| p.home = r"D:\scratch\herdr-target".into()),
        // The private binary lies under the managed build's folder.
        managed_with(|p| p.bin = r"D:\scratch\herdr-target\release\keitora-herdr.exe".into()),
    ] {
        let mut w = World::new();
        w.managed = Some(m);
        assert!(
            matches!(w.guards(), Err(IsolationError::Refused(_))),
            "{:?}",
            w.managed
        );
    }
}

#[test]
fn a_private_home_holding_the_managed_home_is_refused() {
    let mut w = World::new();
    w.managed = Some(managed_with(|p| {
        p.home = PathBuf::from(HOME).join("live-herdr").join("herdr")
    }));
    assert!(matches!(
        w.guards(),
        Err(IsolationError::Refused(e)) if e.contains("holds a live home")
    ));
}

// A managed PID that shows the isolated binary's name is never killed by the teardown.
#[test]
fn teardown_never_kills_the_managed_pid() {
    let w = World::new().with_managed();
    w.script_happy_start();
    let server = Arc::new(w.guards().unwrap()).start().unwrap();
    assert_eq!(
        server.live.managed.as_ref().map(|m| m.pid()),
        Some(MANAGED_PID)
    );
    w.os.image_pids.lock().unwrap().push(MANAGED_PID);
    w.os.parents.lock().unwrap().push((MANAGED_PID, CHILD_PID));
    w.live.push_json(&live_status());
    let issues = match server.teardown() {
        Err(IsolationError::Teardown(i)) => i,
        other => panic!("{other:?}"),
    };
    assert!(
        issues
            .iter()
            .any(|i| i == &format!("live pid {MANAGED_PID} runs the isolated binary; not killed")),
        "{issues:?}"
    );
    assert!(w.os.killed.lock().unwrap().is_empty());
}

// A live config dir that isn't there has nothing to leak into; any other failure to read
// it, or a failure below it, still fails closed.
#[test]
fn live_leaks_tolerate_a_missing_live_config_dir() {
    let w = World::new();
    assert_eq!(
        live_leaks(w.os.as_ref(), Path::new(r"C:\none"), RUN, None).unwrap(),
        Vec::<String>::new()
    );
    w.os.list_errors
        .lock()
        .unwrap()
        .insert(live_config(), io::ErrorKind::PermissionDenied);
    assert!(matches!(
        live_leaks(w.os.as_ref(), &live_config(), RUN, None),
        Err(IsolationError::Snapshot(_))
    ));
    let w = World::new();
    w.os.dirs
        .lock()
        .unwrap()
        .remove(&live_config().join("session-snapshots"));
    assert!(matches!(
        live_leaks(w.os.as_ref(), &live_config(), RUN, None),
        Err(IsolationError::Snapshot(_))
    ));
}

#[test]
fn live_leaks_check_the_managed_app_dir() {
    let w = World::new().with_managed();
    let g = w.guards().unwrap();
    assert_eq!(g.managed_config_dir(), Some(managed_paths().app_dir()));
    assert_eq!(g.check_leaks(None), Ok(0));
    w.os.dirs
        .lock()
        .unwrap()
        .get_mut(&managed_paths().app_dir())
        .unwrap()
        .push(file(&format!("{RUN}.lock"), 0));
    assert!(matches!(
        g.check_leaks(None),
        Err(IsolationError::Leak(l)) if l.iter().any(|l| l.contains(RUN))
    ));
    // The isolated marker copied there is a leak too.
    let w = World::new().with_managed();
    let g = w.guards().unwrap();
    let stray = managed_paths().app_dir().join("stray.sock");
    w.os.dirs
        .lock()
        .unwrap()
        .get_mut(&managed_paths().app_dir())
        .unwrap()
        .push(file("stray.sock", 20));
    w.os.files
        .lock()
        .unwrap()
        .insert(stray, format!("{CHILD_PID}:111"));
    let iso = Marker {
        pid: CHILD_PID,
        nanos: 111,
    };
    assert!(matches!(
        g.check_leaks(Some(iso)),
        Err(IsolationError::Leak(l)) if l.iter().any(|l| l.contains("stray.sock"))
    ));
}

#[test]
fn shared_state_includes_the_managed_markers() {
    let w = World::new().with_managed();
    let g = w.guards().unwrap();
    let before = g.shared_state().unwrap();
    assert_eq!(
        before.managed_api_marker,
        Some(format!("{MANAGED_PID}:888"))
    );
    assert_eq!(
        before.managed_client_marker,
        Some(format!("{MANAGED_PID}:888"))
    );
    w.os.files
        .lock()
        .unwrap()
        .insert(managed_paths().api_socket, format!("{MANAGED_PID}:889"));
    assert_eq!(
        shared_state_changes(&before, &g.shared_state().unwrap()),
        vec!["managed api marker contents changed"]
    );
    w.os.files
        .lock()
        .unwrap()
        .remove(&managed_paths().client_socket);
    assert!(shared_state_changes(&before, &g.shared_state().unwrap())
        .contains(&"managed client marker contents changed".to_string()));
    // Without a managed server to protect, the slots stay empty.
    let w = World::new();
    let s = w.guards().unwrap().shared_state().unwrap();
    assert_eq!(
        (s.managed_api_marker, s.managed_client_marker),
        (None, None)
    );
}

#[test]
fn the_trace_var_is_added_only_when_asked_and_points_into_the_private_home() {
    assert!(!fork_server_vars(None)
        .iter()
        .any(|(k, _)| k == PERF_TRACE_VAR));
    let vars = fork_server_vars(Some(Path::new(HOME)));
    let trace = vars
        .iter()
        .find(|(k, _)| k == PERF_TRACE_VAR)
        .map(|(_, v)| PathBuf::from(v))
        .unwrap();
    assert_eq!(trace, PathBuf::from(HOME).join("perf-trace.txt"));
    assert!(is_under(&trace.to_string_lossy(), HOME));
    assert_eq!(check_server_vars(&vars), Ok(()));
    // Only `KEITORA_PERF_TRACE=1` asks; an operator's path is never taken.
    assert!(trace_asked(&os_vars(&[("KEITORA_PERF_TRACE", "1")])));
    assert!(trace_asked(&os_vars(&[("keitora_perf_trace", "1")])));
    for v in ["0", "", r"C:\Users\x\trace.txt", "true"] {
        assert!(!trace_asked(&os_vars(&[("KEITORA_PERF_TRACE", v)])), "{v}");
    }
    assert!(!trace_asked(&[]));
}

const LOCAL_APP_DATA: &str = r"C:\Users\x\AppData\Local";

/// The OS's own folders for the profile [`PROFILE`].
fn os_dirs() -> keitora_core::run::OsDirs {
    keitora_core::run::OsDirs {
        home: Some(PROFILE.into()),
        config: Some(r"C:\Users\x\AppData\Roaming".into()),
        data_local: Some(LOCAL_APP_DATA.into()),
        state: None,
    }
}

/// `<local app data>\<app id>\live-herdr\herdr`: the installed app's managed server home.
fn installed_managed_home() -> PathBuf {
    PathBuf::from(LOCAL_APP_DATA)
        .join(keitora_app::boot::identity_args().data_dir_name)
        .join(keitora_core::run::SERVER_DIR)
        .join("herdr")
}

// The managed server is found where the installed app keeps it: its data folder under the
// OS's local app data, then `live-herdr\herdr`, its sockets in the fork's own folder.
#[test]
fn the_managed_server_is_found_in_the_installed_apps_data_folder() {
    let m = managed_server_paths(&os_dirs()).unwrap();
    let home = installed_managed_home();
    assert_eq!(m.home, home);
    let app = home.join("config").join("keitora-herdr");
    assert_eq!(m.api_socket, app.join("herdr.sock"));
    assert_eq!(m.client_socket, app.join("herdr-client.sock"));
    assert_eq!(m.bin, PathBuf::new());
}

// A perf run's temp `KEITORA_CONFIG_HOME` / `KEITORA_DATA_DIR`, or a Test-home shell's moved
// `LOCALAPPDATA` and profile, never move the server the guards protect: it is the installed
// app's, from the OS's own folders. The same Run settings over that env land elsewhere, so
// reading the env would protect the wrong server.
#[test]
fn the_managed_server_ignores_every_run_override_in_the_env() {
    use keitora_core::run::{env_names, resolve_with, Guard, RunArgs};
    let scratch = r"D:\scratch\perf-run";
    let at = |sub: &str| format!(r"{scratch}\{sub}");
    let overrides = [
        (env_names::KEITORA_HOME, at("home")),
        (env_names::CONFIG_HOME, at("config")),
        (env_names::DATA_DIR, at("data")),
        (env_names::USER_HOME, at("user")),
        (env_names::HERDR_BIN, at("herdr.exe")),
        (env_names::USERPROFILE, at("profile")),
        (env_names::HOME, at("profile")),
        (env_names::LOCALAPPDATA, at("local")),
        (env_names::XDG_STATE_HOME, at("state")),
        (env_names::PANE_ENV, "process".to_string()),
    ];
    let env = |k: &str| {
        overrides
            .iter()
            .find(|(n, _)| n.eq_ignore_ascii_case(k))
            .map(|(_, v)| OsString::from(v))
    };
    let args = RunArgs {
        installed: true,
        ..keitora_app::boot::identity_args()
    };
    let homes = resolve_with(&args, &env, &os_dirs(), &[], Guard::Off)
        .unwrap()
        .homes
        .unwrap();
    let moved = keitora_live::server::installed::installed_server_paths(&homes);
    assert!(
        is_under(&moved.home.to_string_lossy(), scratch),
        "{moved:?}"
    );
    let m = managed_to_protect(&os_dirs()).unwrap();
    assert_eq!(m.home, installed_managed_home());
    assert_ne!(m.home, moved.home);
}

// With no OS folder to name it from, the run is refused rather than left unprotected.
#[test]
fn a_managed_server_that_cannot_be_named_refuses_the_run() {
    let none = keitora_core::run::OsDirs {
        home: None,
        config: None,
        data_local: None,
        state: None,
    };
    assert!(matches!(
        managed_to_protect(&none),
        Err(IsolationError::Refused(m)) if m.contains("managed server")
    ));
}
