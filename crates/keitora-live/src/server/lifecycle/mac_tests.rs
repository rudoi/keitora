//! The lifecycle with a Mac's rules: what may be adopted, called, stopped and ended. Every
//! condition has a test in which it alone fails, and nothing is then sent, ended or deleted.
//! The system is a fake, so these run on every Unix, not only on a Mac.

use std::collections::BTreeMap;
use std::sync::atomic::{AtomicU32, Ordering};

use keitora_core::run::DataLayout;

use super::*;
use crate::server::isolation::{CpuSample, ExitWaiter, Peer};
use crate::server::platform::{MacRules, WindowsRules};

mod live_agents;

const BIN: &str = "/opt/keitora-test/keitora-herdr";
const PID: u32 = 4242;
const START: u64 = 7_000;
const ME: u32 = 501;
const MOVED: &str = "the terminal server's program was moved, replaced or deleted; quit its \
                     sessions, then end process 4242";

fn os(pairs: &[(&str, &str)]) -> Vec<(OsString, OsString)> {
    pairs
        .iter()
        .map(|(k, v)| (OsString::from(k), OsString::from(v)))
        .collect()
}

fn vars() -> Vec<(OsString, OsString)> {
    os(&[
        ("HOME", "/Users/x"),
        ("SHELL", "/bin/sh"),
        ("PATH", "/usr/bin:/bin"),
        ("XDG_CONFIG_HOME", "/Users/x/.config"),
        ("HERDR_SOCKET_PATH", "/elsewhere.sock"),
        ("HERDR_PANE_ID", "w1:p1"),
        ("KEITORA_PANE", "1"),
        ("GIT_DIR", "/elsewhere/.git"),
    ])
}

fn pane_vars() -> Vec<(String, OsString)> {
    vec![
        ("KEITORA_PANE".into(), "1".into()),
        ("KEITORA_HOME".into(), "/t/kh".into()),
    ]
}

fn quiet_gate() -> Result<LiveGate, String> {
    Ok(LiveGate::new(Arc::new(
        crate::server::live_fakes::FakePeers::stopped(),
    )))
}

fn settings(data: &Path, life: ServerLife) -> ServerSettings {
    ServerSettings {
        bin: BIN.into(),
        home: DataLayout::new(data).root.join("herdr"),
        api_socket: None,
        client_socket: None,
        life,
        pane_env: PaneEnv::Process,
    }
}

fn spec<'a>(
    data: &'a Path,
    vars: &'a [(OsString, OsString)],
    life: ServerLife,
) -> LiveShellSpec<'a> {
    LiveShellSpec {
        rules: &MacRules,
        server: settings(data, life),
        data_dir: data,
        allowed: vec!["/t/repos/proj".into()],
        live: &[],
        vars,
        pane_vars: pane_vars(),
        app_dir: None,
        update_home: Some("/Users/x".into()),
        cli_dir: None,
        login_path: None,
    }
}

const DATA: &str = "/t/data";

fn home(life: ServerLife) -> ServerHome {
    ServerHome::live_shell(quiet_gate, spec(Path::new(DATA), &vars(), life)).unwrap()
}

fn home_with(vars: &[(OsString, OsString)], data: &str) -> Result<ServerHome, ServerError> {
    ServerHome::live_shell(
        quiet_gate,
        spec(Path::new(data), vars, ServerLife::Detached),
    )
}

fn why<T: fmt::Debug>(r: Result<T, ServerError>) -> String {
    match r {
        Err(ServerError::Refused(m) | ServerError::NotOurs(m) | ServerError::Down(m)) => m,
        r => panic!("{r:?}"),
    }
}

fn not_ours<T: fmt::Debug>(r: Result<T, ServerError>) -> String {
    match r {
        Err(ServerError::NotOurs(m)) => m,
        r => panic!("{r:?}"),
    }
}

// ---- the fake system ------------------------------------------------------------

/// A change of the fake system.
type Change = fn(&mut World);

/// What the fake system says.
struct World {
    probes: [EndpointProbe; 2],
    peers: [Option<Peer>; 2],
    procs: BTreeMap<u32, ProcessFacts>,
    files: BTreeMap<PathBuf, String>,
    /// Everything that changes or asks something, in order.
    log: Vec<String>,
    user: Option<u32>,
    private: Result<(), String>,
    kernel: Option<PathBuf>,
    same_file: bool,
    status: Value,
    /// What a spawn makes of the sockets.
    ready: bool,
    /// The spawned process ends at once.
    exits: bool,
    /// A spawned process has no readable start time.
    no_start: bool,
    stop_works: bool,
    /// Whether `server stop` itself reports a failure.
    stop_fails: bool,
    /// Whether a server that stops leaves its sockets answering.
    stop_leaves_sockets: bool,
    kill: Result<(), String>,
    /// Whether a kill that passes ends the process.
    kill_works: bool,
    panes: Vec<(String, String)>,
    spawned_env: BTreeMap<String, Option<String>>,
    spawned_dir: Option<PathBuf>,
    /// What to do to the world at the n-th `process` read from now.
    at_read: Option<(u32, Change)>,
    /// What to do to the world at each sleep.
    at_sleep: Option<Change>,
}

struct Fake {
    w: Arc<Mutex<World>>,
    api: String,
    pane: AtomicU32,
}

fn alive(start_time: u64) -> ProcessFacts {
    ProcessFacts {
        alive: true,
        image: BIN.into(),
        start_time,
        uid: Some(ME),
    }
}

fn peer(pid: u32) -> Option<Peer> {
    Some(Peer { pid, uid: Some(ME) })
}

impl World {
    /// The home's own server answers both sockets.
    fn serve(&mut self) {
        self.probes = [EndpointProbe::Present; 2];
        self.peers = [peer(PID); 2];
        self.procs.insert(PID, alive(START));
    }

    /// The server ended as a crash ends it: its socket files are left.
    fn crash(&mut self) {
        self.probes = [EndpointProbe::Absent; 2];
        self.peers = [None; 2];
        self.procs.remove(&PID);
    }
}

impl Fake {
    fn new(home: &ServerHome) -> Arc<Fake> {
        let api = home.sockets().api.to_string_lossy().into_owned();
        Arc::new(Fake {
            w: Arc::new(Mutex::new(World {
                probes: [EndpointProbe::Absent; 2],
                peers: [None; 2],
                procs: BTreeMap::new(),
                files: BTreeMap::new(),
                log: Vec::new(),
                user: Some(ME),
                private: Ok(()),
                kernel: Some(BIN.into()),
                same_file: true,
                status: serde_json::json!({
                    "running": true, "version": "0.9.5", "socket": api,
                    "capabilities": {"detached_server_daemon": true}
                }),
                ready: true,
                exits: false,
                no_start: false,
                stop_works: true,
                stop_fails: false,
                stop_leaves_sockets: false,
                kill: Ok(()),
                kill_works: true,
                panes: Vec::new(),
                spawned_env: BTreeMap::new(),
                spawned_dir: None,
                at_read: None,
                at_sleep: None,
            })),
            api,
            pane: AtomicU32::new(1),
        })
    }

    fn w(&self) -> MutexGuard<'_, World> {
        lock(&self.w)
    }

    fn which(&self, name: &str) -> usize {
        usize::from(name != self.api)
    }

    fn log(&self) -> Vec<String> {
        self.w().log.clone()
    }

    fn record(&self) -> Option<String> {
        let path = start_record::path(&DataLayout::new(Path::new(DATA)).root.join("herdr"));
        self.w().files.get(&path).cloned()
    }

    fn set_record(&self, text: &str) {
        let path = start_record::path(&DataLayout::new(Path::new(DATA)).root.join("herdr"));
        self.w().files.insert(path, text.into());
    }

    fn spawn(&self, cmd: Command, what: &str) {
        let mut w = self.w();
        w.log.push(what.into());
        w.spawned_env = cmd
            .get_envs()
            .map(|(k, v)| {
                (
                    k.to_string_lossy().into_owned(),
                    v.map(|v| v.to_string_lossy().into_owned()),
                )
            })
            .collect();
        w.spawned_dir = cmd.get_current_dir().map(Path::to_path_buf);
        // A new server runs the file at the bundled path now.
        w.same_file = true;
        if w.ready {
            w.serve();
        } else {
            w.procs.insert(PID, alive(START));
        }
        if w.exits {
            w.crash();
        }
        if w.no_start {
            w.procs.insert(
                PID,
                ProcessFacts {
                    image: String::new(),
                    uid: None,
                    ..alive(0)
                },
            );
        }
    }
}

/// Assert that nothing was sent, ended, deleted or started.
fn untouched(fake: &Fake) {
    let log = fake.log();
    assert!(
        !log.iter().any(|l| ["run ", "kill ", "remove ", "spawn"]
            .iter()
            .any(|p| l.starts_with(p))),
        "{log:?}"
    );
}

impl ServerOps for Fake {
    fn endpoint_probe(&self, name: &str) -> EndpointProbe {
        self.w().probes[self.which(name)]
    }
    fn endpoint_peer(&self, name: &str) -> Option<Peer> {
        self.w().peers[self.which(name)]
    }
    fn process(&self, pid: u32) -> Option<ProcessFacts> {
        let mut w = self.w();
        if let Some((n, change)) = w.at_read.take() {
            match n {
                0 => change(&mut w),
                n => w.at_read = Some((n - 1, change)),
            }
        }
        w.procs.get(&pid).cloned()
    }
    fn read_file(&self, p: &Path) -> io::Result<String> {
        match self.w().files.get(p) {
            Some(t) if t == "<unreadable>" => Err(io::ErrorKind::PermissionDenied.into()),
            Some(t) => Ok(t.clone()),
            None => Err(io::ErrorKind::NotFound.into()),
        }
    }
    fn write_file(&self, p: &Path, text: &str) -> io::Result<()> {
        let mut w = self.w();
        w.log.push(format!("write {}", p.display()));
        w.files.insert(p.into(), text.into());
        Ok(())
    }
    fn create_dir_all(&self, p: &Path) -> io::Result<()> {
        self.w().log.push(format!("mkdir {}", p.display()));
        Ok(())
    }
    fn remove(&self, p: &Path) -> io::Result<()> {
        let mut w = self.w();
        w.log.push(format!("remove {}", p.display()));
        w.files.remove(p);
        Ok(())
    }
    fn spawn_kill_on_close(
        &self,
        cmd: Command,
        _: &Path,
    ) -> Result<Box<dyn ServerProcess>, IsolationError> {
        self.spawn(cmd, "spawn group");
        Ok(Box::new(Group(Arc::clone(&self.w))))
    }
    fn spawn_detached(&self, cmd: Command, _: &Path) -> Result<u32, IsolationError> {
        self.spawn(cmd, "spawn detached");
        Ok(PID)
    }
    fn kill(&self, id: ProcessId, image: &Path) -> io::Result<()> {
        let mut w = self.w();
        w.log.push(format!(
            "kill {} {} {}",
            id.pid,
            id.start_time,
            image.display()
        ));
        w.kill.clone().map_err(io::Error::other)?;
        if w.kill_works {
            w.crash();
        }
        Ok(())
    }
    fn exit_waiter(&self, id: ProcessId) -> io::Result<ExitWaiter> {
        self.w()
            .log
            .push(format!("wait {} {}", id.pid, id.start_time));
        // Waits as the real one does: until the process is gone.
        let world = Arc::downgrade(&self.w);
        Ok(Box::new(move || {
            while world
                .upgrade()
                .is_some_and(|w| lock(&w).procs.contains_key(&id.pid))
            {
                std::thread::sleep(Duration::from_millis(1));
            }
            None
        }))
    }
    fn wait_exit(&self, id: ProcessId, limit: Duration) -> io::Result<bool> {
        let mut w = self.w();
        w.log
            .push(format!("wait-exit {} {}", id.pid, limit.as_secs()));
        Ok(!w.procs.contains_key(&id.pid))
    }
    fn kernel_path(&self, _: &Path) -> io::Result<PathBuf> {
        self.w()
            .kernel
            .clone()
            .ok_or_else(|| io::ErrorKind::NotFound.into())
    }
    fn runs_file(&self, _: u32, _: &Path) -> bool {
        self.w().same_file
    }
    fn user(&self) -> Option<u32> {
        self.w().user
    }
    fn private_dir(&self, p: &Path) -> io::Result<()> {
        self.w().log.push(format!("private {}", p.display()));
        Ok(())
    }
    fn check_private(&self, _: &Path, _: &[&Path]) -> Result<(), String> {
        self.w().private.clone()
    }
    fn replace_file(&self, p: &Path, text: &str) -> io::Result<()> {
        let mut w = self.w();
        w.log.push(format!("replace {}", p.display()));
        w.files.insert(p.into(), text.into());
        Ok(())
    }
    fn run(&self, cmd: Command, label: &str, d: Duration) -> Result<RawOutput, HerdrError> {
        let args: Vec<String> = cmd
            .get_args()
            .map(|a| a.to_string_lossy().into_owned())
            .collect();
        let mut w = self.w();
        w.log.push(format!("run {label} {}", d.as_secs()));
        let words: Vec<&str> = args.iter().map(String::as_str).collect();
        let stdout = match words[..] {
            ["status", ..] => w.status.to_string(),
            ["server", "stop"] if w.stop_fails => {
                return Ok(RawOutput {
                    success: false,
                    code: Some(1),
                    stdout: String::new(),
                    stderr: "no answer".into(),
                })
            }
            ["server", "stop"] => {
                if w.stop_works {
                    w.crash();
                    if w.stop_leaves_sockets {
                        w.probes = [EndpointProbe::Present; 2];
                    }
                }
                "{}".into()
            }
            ["workspace", "create", ..] => {
                let n = self.pane.fetch_add(1, Ordering::SeqCst);
                let (p, t) = (format!("p{n}"), format!("t{n}"));
                w.panes.push((p.clone(), t.clone()));
                serde_json::json!({"result": {"root_pane": {"workspace_id": "w1", "pane_id": p, "terminal_id": t}}})
                    .to_string()
            }
            ["pane", "list"] => {
                let panes: Vec<Value> = w
                    .panes
                    .iter()
                    .map(|(p, t)| serde_json::json!({"workspace_id": "w1", "pane_id": p, "terminal_id": t}))
                    .collect();
                serde_json::json!({"result": {"panes": panes}}).to_string()
            }
            _ => "{}".into(),
        };
        Ok(RawOutput {
            success: true,
            code: Some(0),
            stdout,
            stderr: String::new(),
        })
    }
    fn sleep(&self, _: Duration) {
        let mut w = self.w();
        if let Some(f) = w.at_sleep {
            f(&mut w);
        }
    }
}

/// A kill-on-close server in the fake system.
struct Group(Arc<Mutex<World>>);

impl Group {
    fn runs(&self) -> bool {
        lock(&self.0).procs.contains_key(&PID)
    }
}

impl ServerProcess for Group {
    fn pid(&self) -> u32 {
        PID
    }
    fn exit_waiter(&self) -> io::Result<ExitWaiter> {
        Ok(Box::new(|| Some(7)))
    }
    fn try_wait(&mut self) -> io::Result<Option<i32>> {
        Ok((!self.runs()).then_some(1))
    }
    fn wait_exit(&mut self, _: Duration) -> io::Result<Option<i32>> {
        self.try_wait()
    }
    fn terminate_job(&mut self) -> io::Result<()> {
        let mut w = lock(&self.0);
        w.log.push("terminate group".into());
        w.crash();
        Ok(())
    }
    fn job_pids(&self) -> io::Result<Vec<u32>> {
        Ok(self.runs().then_some(PID).into_iter().collect())
    }
    fn cpu(&self) -> io::Result<CpuSample> {
        Err(io::ErrorKind::Unsupported.into())
    }
}

fn server(life: ServerLife) -> (Server, Arc<Fake>) {
    let home = home(life);
    let fake = Fake::new(&home);
    (Server::new(home, fake.clone()), fake)
}

/// A detached server this process started, with the log emptied.
fn started() -> (Server, Arc<Fake>) {
    let (server, fake) = server(ServerLife::Detached);
    server.ensure().unwrap();
    fake.w().log.clear();
    (server, fake)
}

/// A detached server another run left, not adopted yet.
fn left() -> (Server, Arc<Fake>) {
    let (server, fake) = server(ServerLife::Detached);
    fake.w().serve();
    (server, fake)
}

/// A server on the fake system for another module's tests, its lane, and what its panes carry.
pub(crate) fn fake_server() -> (Server, PathBuf, Vec<(String, OsString)>) {
    let (server, _) = server(ServerLife::Detached);
    (server, "/t/repos/proj".into(), pane_vars())
}

fn record_of(pid: u32, start_time: u64) -> String {
    start_record::text(ProcessId { pid, start_time })
}

// ---- the home -------------------------------------------------------------------

#[test]
fn the_home_lives_in_the_data_folder_with_a_scrubbed_env() {
    let h = home(ServerLife::Detached);
    let dir = DataLayout::new(Path::new(DATA)).root.join("herdr");
    assert_eq!(h.home(), dir);
    assert_eq!(h.sockets().api, dir.join("k.sock"));
    assert_eq!(h.sockets().client, dir.join("k-client.sock"));
    assert_eq!(h.shell(), Path::new("/bin/sh"));
    let env: BTreeMap<&str, &OsStr> = h
        .server_env()
        .iter()
        .map(|(k, v)| (k.as_str(), v.as_os_str()))
        .collect();
    assert_eq!(env["SHELL"], "/bin/sh");
    assert_eq!(env["HERDR_SOCKET_PATH"], dir.join("k.sock").as_os_str());
    assert_eq!(env["HERDR_CONFIG_PATH"], h.config_path().as_os_str());
    assert_eq!(env["KEITORA_PANE_ENV"], "process");
    assert_eq!(env["KEITORA_PANE_XDG_CONFIG_HOME"], "/Users/x/.config");
    assert!(!env.contains_key("PATH"));
    for gone in ["HERDR_PANE_ID", "KEITORA_PANE", "GIT_DIR"] {
        assert!(h.env().remove.iter().any(|r| r == gone), "{gone}");
    }
    assert_eq!(
        h.scope().agents.update_home.as_deref(),
        Some(Path::new("/Users/x"))
    );
}

#[test]
fn the_home_refuses_live_homes_in_any_case_and_what_is_no_plain_path() {
    for bad in [
        "/Users/x/.keitora",
        "/Users/x/.keitora/d",
        "/Users/x/.KEITORA/d",
        "/Users/x/.herdr",
        "/users/X/.Herdr/d",
        "relative",
        "/t/../u",
    ] {
        let r = home_with(&vars(), bad);
        assert!(matches!(r, Err(ServerError::Refused(_))), "{bad}: {r:?}");
    }
    let mut v = vars();
    v.push(("KEITORA_HOME".into(), "/t/Data".into()));
    assert!(home_with(&v, DATA).is_err(), "another case of a live home");
    let vars = vars();
    let mut s = spec(Path::new(DATA), &vars, ServerLife::Detached);
    let live = [PathBuf::from("/t/data/live-herdr")];
    s.live = &live;
    assert!(ServerHome::live_shell(quiet_gate, s).is_err());
}

#[test]
fn the_home_refuses_overlapping_the_bundled_folder() {
    let vars = vars();
    let mut s = spec(Path::new(DATA), &vars, ServerLife::Detached);
    s.server.bin = s.server.home.join("keitora-herdr");
    assert!(why(ServerHome::live_shell(quiet_gate, s)).contains("overlap"));
}

#[test]
fn a_home_whose_sockets_have_no_room_or_are_the_live_ones_is_refused() {
    let long = format!("/t/{}", "a".repeat(100));
    assert!(why(home_with(&vars(), &long)).ends_with("macOS allows 103: use a shorter data folder"));
    let vars = vars();
    let mut s = spec(Path::new(DATA), &vars, ServerLife::Detached);
    s.server.api_socket = Some("/Users/x/.keitora/herdr/config/herdr/herdr.sock".into());
    assert!(why(ServerHome::live_shell(quiet_gate, s)).contains("live socket"));
}

#[test]
fn a_lane_is_a_plain_absolute_folder_and_a_home_needs_a_usable_shell() {
    for bad in ["relative", "/t/../u", ""] {
        let vars = vars();
        let mut s = spec(Path::new(DATA), &vars, ServerLife::Detached);
        s.allowed = vec![bad.into()];
        assert!(ServerHome::live_shell(quiet_gate, s).is_err(), "{bad}");
    }
    for shell in ["/usr/bin/false", "/no/such/shell", "sh"] {
        let mut v = vars();
        v.retain(|(k, _)| k != "SHELL");
        assert!(home_with(&v, DATA).is_err(), "none");
        v.push(("SHELL".into(), shell.into()));
        assert!(home_with(&v, DATA).is_err(), "{shell}");
        // A home only to stop its server has no use for one.
        let h = ServerHome::to_stop(
            &MacRules,
            settings(Path::new(DATA), ServerLife::Detached),
            &v,
        )
        .unwrap();
        assert_eq!(h.shell(), Path::new("/bin/zsh"));
    }
}

#[test]
fn the_live_gate_is_made_only_for_a_home_that_passes_its_own_checks() {
    let vars = vars();
    let s = spec(Path::new("/Users/x/.keitora"), &vars, ServerLife::Detached);
    assert!(ServerHome::live_shell(|| panic!("never made"), s).is_err());
    let s = spec(Path::new(DATA), &vars, ServerLife::Detached);
    assert_eq!(
        why(ServerHome::live_shell(|| Err("no reads".into()), s)),
        "no reads"
    );
}

/// Both rule sets build the same home from settings either can read.
#[test]
fn each_rule_set_names_its_own_endpoints_and_shell() {
    let build = |rules: &'static dyn PlatformRules, home: &str, vars: &[(OsString, OsString)]| {
        let s = ServerSettings::for_tests("/b/keitora-herdr".into(), home.into());
        ServerHome::assemble_with(rules, false, s, &[], vars, Vec::new(), || {
            Ok(HomeScope {
                allowed: Vec::new(),
                gate: quiet_gate().unwrap(),
                agents: LiveAgents {
                    flavor: rules.flavor(),
                    forbidden: Vec::new(),
                    server_path: None,
                    update_home: None,
                },
            })
        })
    };
    let mac = build(&MacRules, "/t/h", &vars()).unwrap();
    assert!(mac.by_peers());
    assert_eq!(mac.endpoints()[1], "/t/h/k-client.sock");
    let sys = os(&[("SystemRoot", r"C:\Windows")]);
    // A Windows home is no absolute path here, and a Mac one none there.
    assert!(build(&MacRules, r"C:\t\h", &vars()).is_err());
    assert!(build(&WindowsRules, "/t/h", &sys).is_err());
}

// ---- starting -------------------------------------------------------------------

#[test]
fn a_start_makes_private_folders_then_the_config_then_spawns_then_records() {
    let (server, fake) = server(ServerLife::Detached);
    let dir = server.home().home().to_path_buf();
    let got = server.ensure().unwrap();
    assert_eq!(
        got,
        Ensured::Started(Started {
            pid: PID,
            start_time: START,
            version: Some("0.9.5".into())
        })
    );
    let log = fake.log();
    let at = |what: String| {
        log.iter()
            .position(|l| *l == what)
            .unwrap_or_else(|| panic!("{what}: {log:?}"))
    };
    let config = at(format!("write {}", server.home().config_path().display()));
    let spawn = at("spawn detached".into());
    let record = at(format!(
        "replace {}",
        dir.join(start_record::FILE).display()
    ));
    assert!(at(format!("private {}", dir.display())) < config);
    assert!(config < spawn && spawn < record);
    for f in server.home().session_paths() {
        assert!(at(format!("remove {}", f.display())) < spawn);
    }
    assert!(record < at("run status server --json 3".into()));
    assert_eq!(fake.record(), Some(record_of(PID, START)));
    let config = fake.w().files[&server.home().config_path()].clone();
    assert!(config.contains("default_shell = '/bin/sh'\nshell_mode = \"login\""));
    // No socket file is ever deleted.
    assert!(!log
        .iter()
        .any(|l| l.starts_with("remove") && l.ends_with(".sock")));
    assert!(!log.iter().any(|l| l.starts_with("kill")));
}

#[test]
fn a_start_spawns_the_server_with_exactly_its_env_in_its_home() {
    let vars = vars();
    let mut s = spec(Path::new(DATA), &vars, ServerLife::Detached);
    s.login_path = Some(LoginPath::new(
        || Ok("/x:/usr/bin".into()),
        Some("/bin".into()),
    ));
    let home = ServerHome::live_shell(quiet_gate, s).unwrap();
    let dir = home.home().to_path_buf();
    let fake = Fake::new(&home);
    Server::new(home, fake.clone()).ensure().unwrap();
    let w = fake.w();
    let env = |k: &str| w.spawned_env.get(k).cloned().flatten();
    assert_eq!(w.spawned_dir.as_deref(), Some(dir.as_path()));
    assert_eq!(env("PATH").unwrap(), "/x:/usr/bin:/bin");
    assert_eq!(env("HERDR_MACOS_SERVER_CONTEXT").unwrap(), "user");
    assert_eq!(env("SHELL").unwrap(), "/bin/sh");
    for gone in ["HERDR_PANE_ID", "KEITORA_PANE", "GIT_DIR"] {
        assert_eq!(w.spawned_env[gone], None, "{gone}");
    }
}

#[test]
fn a_kill_on_close_start_asks_for_no_user_context_and_ends_with_its_group() {
    let (server, fake) = server(ServerLife::KillOnClose);
    fake.w().status["capabilities"]["detached_server_daemon"] = false.into();
    server.ensure().unwrap();
    assert!(!fake
        .w()
        .spawned_env
        .contains_key("HERDR_MACOS_SERVER_CONTEXT"));
    assert_eq!(fake.record(), Some(record_of(PID, START)));
    server.status().unwrap();
    fake.w().stop_works = false;
    server.stop().unwrap();
    assert!(fake.log().contains(&"run server stop 16".to_string()));
    assert!(fake.log().contains(&"terminate group".to_string()));
    assert_eq!(fake.record(), None);
    assert!(server.last_stop().unwrap().process_gone);
}

#[test]
fn a_kill_on_close_start_never_adopts_anything() {
    let full = |w: &mut World| w.serve();
    let one = |w: &mut World| w.probes[1] = EndpointProbe::Present;
    let doubt = |w: &mut World| w.probes[0] = EndpointProbe::Other(13);
    for spoil in [full as Change, one, doubt] {
        let (server, fake) = server(ServerLife::KillOnClose);
        spoil(&mut fake.w());
        assert_eq!(server.ensure(), Err(ServerError::AlreadyRunning));
        untouched(&fake);
    }
    let (server, fake) = server(ServerLife::KillOnClose);
    fake.set_record(&record_of(PID, START));
    fake.w().procs.insert(PID, alive(START));
    assert_eq!(server.ensure(), Err(ServerError::AlreadyRunning));
    untouched(&fake);
}

/// The server to be calls itself detached: it handed off to another process.
#[test]
fn a_kill_on_close_start_that_hands_off_is_torn_down() {
    let (server, fake) = server(ServerLife::KillOnClose);
    assert!(not_ours(server.ensure()).contains("detached"));
    assert!(fake.log().contains(&"terminate group".to_string()));
    assert_eq!(fake.record(), None);
}

#[test]
fn a_start_is_refused_while_a_start_record_names_a_process_that_may_run() {
    let (server, fake) = server(ServerLife::Detached);
    fake.w().procs.insert(99, alive(5));
    fake.set_record(&record_of(99, 5));
    assert_eq!(
        not_ours(server.ensure()),
        "a terminal server (process 99) may still be running but doesn't answer"
    );
    // Its process can't be read.
    let unread = ProcessFacts {
        image: String::new(),
        uid: None,
        ..alive(0)
    };
    fake.w().procs.insert(99, unread);
    not_ours(server.ensure());
    for bad in [
        "",
        "{",
        "<unreadable>",
        r#"{"version":9,"pid":99,"start_time":5}"#,
    ] {
        fake.set_record(bad);
        not_ours(server.ensure());
        not_ours(server.stop_found());
    }
    untouched(&fake);
}

#[test]
fn a_clear_start_record_doesnt_hold_a_start_back() {
    for (text, procs) in [(record_of(99, 5), None), (record_of(99, 5), Some(alive(6)))] {
        let (server, fake) = server(ServerLife::Detached);
        fake.set_record(&text);
        if let Some(f) = procs {
            fake.w().procs.insert(99, f);
        }
        assert!(matches!(server.ensure(), Ok(Ensured::Started(_))));
        assert_eq!(fake.record(), Some(record_of(PID, START)));
    }
}

#[test]
fn a_start_needs_a_readable_helper_and_folders_of_its_own() {
    let (server, fake) = server(ServerLife::Detached);
    fake.w().kernel = None;
    assert!(why(server.ensure()).contains("bundled build"));
    untouched(&fake);
    fake.w().kernel = Some(BIN.into());
    fake.w().private = Err("/t/data/live-herdr/herdr must be yours alone (chmod 700)".into());
    assert!(why(server.ensure()).ends_with("must be yours alone (chmod 700)"));
    untouched(&fake);
}

/// A start ends only the process it spawned, and only as it was right after the spawn.
#[test]
fn a_start_that_fails_ends_only_its_own_child_and_then_forgets_it() {
    let foreign = |w: &mut World| {
        w.ready = false;
        w.at_sleep = Some(|w| {
            w.peers[0] = peer(99);
            w.procs.insert(99, alive(5));
        });
    };
    let mute = |w: &mut World| w.ready = false;
    let wrong_socket = |w: &mut World| w.status["socket"] = "/elsewhere.sock".into();
    let not_running = |w: &mut World| w.status["running"] = false.into();
    for spoil in [foreign as Change, mute, wrong_socket, not_running] {
        let (server, fake) = server(ServerLife::Detached);
        spoil(&mut fake.w());
        assert!(server.ensure().is_err());
        let kills: Vec<String> = fake
            .log()
            .into_iter()
            .filter(|l| l.starts_with("kill"))
            .collect();
        assert_eq!(kills, [format!("kill {PID} {START} {BIN}")]);
        assert_eq!(fake.record(), None, "its child is gone");
    }
}

#[test]
fn a_failed_start_whose_child_stays_keeps_the_record() {
    let (server, fake) = server(ServerLife::Detached);
    {
        let mut w = fake.w();
        w.status["running"] = false.into();
        w.kill = Err("refused".into());
    }
    assert!(server.ensure().is_err());
    assert_eq!(fake.record(), Some(record_of(PID, START)));
    // And the next start doesn't begin a second server on top of it.
    fake.w().probes = [EndpointProbe::Absent; 2];
    assert!(not_ours(server.ensure()).contains("process 4242"));
}

#[test]
fn a_child_that_ends_at_once_is_a_failed_start_with_nothing_to_end() {
    let (server, fake) = server(ServerLife::Detached);
    fake.w().exits = true;
    assert!(matches!(server.ensure(), Err(ServerError::Down(_))));
    assert!(!fake.log().iter().any(|l| l.starts_with("kill")));
}

#[test]
fn a_child_whose_start_time_cant_be_read_is_never_ended() {
    let (server, fake) = server(ServerLife::Detached);
    fake.w().no_start = true;
    assert!(not_ours(server.ensure()).contains("4242"));
    assert!(!fake.log().iter().any(|l| l.starts_with("kill")));
}

/// A start that lost may have put its own record there; it is gone in a moment.
#[test]
fn a_start_waits_out_another_starts_record_and_writes_its_own_again() {
    let (server, fake) = server(ServerLife::Detached);
    fake.w().ready = false;
    fake.w().at_sleep = Some(|w| {
        let path = start_record::path(&DataLayout::new(Path::new(DATA)).root.join("herdr"));
        if !w.procs.contains_key(&99) && w.probes[0] == EndpointProbe::Absent {
            w.serve();
            w.procs.insert(99, alive(5));
            w.files.insert(path, record_of(99, 5));
        } else {
            w.procs.remove(&99);
        }
    });
    assert!(matches!(server.ensure(), Ok(Ensured::Started(_))));
    assert_eq!(fake.record(), Some(record_of(PID, START)));
}

#[test]
fn a_start_refuses_a_second_start_while_running_and_begins_again_once_it_ended() {
    let (server, fake) = started();
    assert_eq!(server.ensure(), Err(ServerError::AlreadyRunning));
    untouched(&fake);
    fake.w().crash();
    assert!(matches!(server.ensure(), Ok(Ensured::Started(_))));
}

/// An unreadable process still counts as running.
#[test]
fn a_server_whose_program_cant_be_read_still_counts_as_running() {
    let (server, fake) = started();
    fake.w().procs.get_mut(&PID).unwrap().image.clear();
    assert_eq!(server.ensure(), Err(ServerError::AlreadyRunning));
}

#[test]
fn a_stop_during_a_start_cancels_it_and_ends_what_it_spawned() {
    let (server, fake) = server(ServerLife::Detached);
    let server = Arc::new(server);
    fake.w().ready = false;
    fake.w().at_sleep = Some(World::serve);
    let stopper = Arc::clone(&server);
    // The first sleep of the start is where the stop comes in.
    let inner = fake.clone();
    let seen = std::thread::spawn(move || {
        while !inner.log().iter().any(|l| l.starts_with("spawn")) {
            std::thread::yield_now();
        }
        stopper.stop()
    });
    let r = server.ensure();
    seen.join().unwrap().unwrap();
    if let Ok(e) = r {
        // The stop came after the start was done: it stopped a running server.
        assert!(matches!(e, Ensured::Started(_)));
    }
    assert!(fake.w().procs.is_empty());
    assert_eq!(fake.record(), None);
}

// ---- ours -----------------------------------------------------------------------

#[test]
fn ensure_adopts_a_server_that_passes_every_check() {
    for record in [None, Some(record_of(PID, START)), Some(record_of(99, 5))] {
        let (server, fake) = left();
        if let Some(r) = &record {
            fake.set_record(r);
        }
        let got = server.ensure().unwrap();
        assert!(matches!(&got, Ensured::Adopted(s) if s.pid == PID && s.start_time == START));
        assert_eq!(fake.log(), ["run status server --json 3"]);
        assert_eq!(fake.record(), record, "an adoption writes nothing");
    }
}

/// Each way a server on our sockets isn't ours, and what is said of it.
fn spoiled() -> Vec<(&'static str, Change, &'static str)> {
    fn proc(w: &mut World) -> &mut ProcessFacts {
        w.procs.get_mut(&PID).unwrap()
    }
    vec![
        (
            "a folder others can write in, or a link",
            |w| w.private = Err("/t must be yours alone (chmod 700)".into()),
            "must be yours alone",
        ),
        (
            "no API peer",
            |w| w.peers[0] = None,
            "no process can be read",
        ),
        (
            "no client peer",
            |w| w.peers[1] = None,
            "no process can be read",
        ),
        (
            "a peer PID of 1",
            |w| w.peers = [peer(1); 2],
            "no process can be read",
        ),
        (
            "two peers",
            |w| {
                w.peers[1] = peer(99);
                w.procs.insert(99, alive(START));
            },
            "the two sockets are served by 4242 and 99",
        ),
        (
            "another user on the API socket",
            |w| {
                w.peers[0] = Some(Peer {
                    pid: PID,
                    uid: Some(0),
                })
            },
            "another user",
        ),
        (
            "no user on the client socket",
            |w| {
                w.peers[1] = Some(Peer {
                    pid: PID,
                    uid: None,
                })
            },
            "another user",
        ),
        ("this user unknown", |w| w.user = None, "can't be read"),
        ("another real user", |w| proc(w).uid = None, "another user"),
        ("its program unreadable", |w| proc(w).image.clear(), MOVED),
        (
            "its file replaced",
            |w| w.same_file = false,
            "quit its sessions, then end process 4242",
        ),
        ("the helper gone", |w| w.kernel = None, MOVED),
        (
            "another program",
            |w| proc(w).image = "/usr/local/bin/herdr".into(),
            "4242 runs /usr/local/bin/herdr, not the bundled build",
        ),
        (
            "another spelling of the program",
            |w| proc(w).image = "/opt/Keitora-Test/keitora-herdr".into(),
            "not the bundled build",
        ),
        (
            "the start record names another process",
            |w| {
                let path = start_record::path(&DataLayout::new(Path::new(DATA)).root.join("herdr"));
                w.files.insert(path, record_of(99, 5));
                w.procs.insert(99, alive(5));
            },
            "a terminal server (process 99) may still be running but doesn't answer",
        ),
        (
            "the start record is malformed",
            |w| {
                let path = start_record::path(&DataLayout::new(Path::new(DATA)).root.join("herdr"));
                w.files.insert(path, "{".into());
            },
            "start record can't be read",
        ),
    ]
}

#[test]
fn ensure_refuses_a_foreign_server() {
    for (name, spoil, says) in spoiled() {
        let (server, fake) = left();
        spoil(&mut fake.w());
        let got = not_ours(server.ensure());
        assert!(got.contains(says), "{name}: {got}");
        untouched(&fake);
        let got = not_ours(server.stop_found());
        assert!(got.contains(says), "stopping, {name}: {got}");
        untouched(&fake);
    }
}

#[test]
fn every_call_is_refused_with_no_herdr_call_when_the_server_is_not_ours() {
    for (name, spoil, says) in spoiled() {
        let (server, fake) = started();
        spoil(&mut fake.w());
        for got in [
            not_ours(server.status()),
            not_ours(server.list()),
            not_ours(server.create(Path::new("/t/repos/proj"), &pane_vars(), None)),
        ] {
            assert!(got.contains(says), "{name}: {got}");
        }
        untouched(&fake);
        // A stop refuses it as well, and leaves it running.
        let got = not_ours(server.stop());
        assert!(got.contains(says), "{name}: {got}");
        untouched(&fake);
        assert!(!server.last_stop().unwrap().process_gone, "{name}");
    }
}

#[test]
fn a_server_with_no_start_time_is_never_ours() {
    let (server, fake) = left();
    fake.w().procs.insert(PID, alive(0));
    assert!(not_ours(server.ensure()).contains("start time"));
    untouched(&fake);
}

/// The sockets answer as another process of the bundled build.
#[test]
fn a_held_server_is_the_one_process_it_was_started_as() {
    let (server, fake) = started();
    fake.w().peers = [peer(99); 2];
    fake.w().procs.insert(99, alive(START));
    assert!(not_ours(server.status()).contains("served by 99, not 4242"));
    untouched(&fake);
    // A reused PID: the held server is gone.
    let (server, fake) = started();
    fake.w().procs.insert(PID, alive(START + 1));
    assert!(matches!(server.status(), Err(ServerError::Down(_))));
    assert_eq!(server.stop(), Ok(()), "it already ended");
    let log = fake.log();
    assert!(
        !log.iter()
            .any(|l| l.starts_with("run") || l.starts_with("kill")),
        "{log:?}"
    );
}

/// What changes while it is checked refuses.
#[test]
fn a_server_that_changes_during_the_check_is_not_ours() {
    // The check reads the process twice; the second read finds another one.
    let (server, fake) = left();
    fake.w().at_read = Some((1, |w| {
        w.procs.insert(PID, alive(START + 1));
    }));
    assert!(not_ours(server.ensure()).contains("changed"));
    untouched(&fake);
    let (server, fake) = left();
    fake.w().at_read = Some((0, |w| w.peers[0] = peer(99)));
    assert!(not_ours(server.ensure()).contains("changed"));
    untouched(&fake);
}

#[test]
fn an_adoption_needs_a_status_that_runs_on_our_socket() {
    for (key, value) in [
        ("socket", Value::from("/elsewhere.sock")),
        ("socket", Value::Null),
        ("running", false.into()),
    ] {
        let (server, fake) = left();
        fake.w().status[key] = value;
        assert!(server.ensure().is_err());
        assert!(server.stop_found().is_err());
        let log = fake.log();
        assert!(
            !log.iter()
                .any(|l| l.contains("stop") || l.starts_with("kill")),
            "{log:?}"
        );
        assert!(fake.w().procs.contains_key(&PID));
    }
}

/// One socket answering, or one that can't be probed, is never "started over".
#[test]
fn a_home_that_is_not_empty_goes_to_adopt_and_is_never_started_over() {
    for (which, probe) in [
        (0, EndpointProbe::Present),
        (1, EndpointProbe::Present),
        (0, EndpointProbe::Other(13)),
        (1, EndpointProbe::Other(38)),
    ] {
        let (server, fake) = server(ServerLife::Detached);
        fake.w().probes[which] = probe;
        not_ours(server.ensure());
        not_ours(server.stop_found());
        untouched(&fake);
    }
}

// ---- an earlier build's server ----------------------------------------------------

const OLD_BUILD: &str = "couldn't stop the old build's server";

/// This app's server of an earlier build: it passes every check, the start record names it,
/// and the file at the bundled path was replaced since it started.
fn old_build_left() -> (Server, Arc<Fake>) {
    let (server, fake) = left();
    fake.set_record(&record_of(PID, START));
    fake.w().same_file = false;
    (server, fake)
}

#[test]
fn an_earlier_builds_server_is_stopped_by_its_own_stop_then_started_afresh() {
    let (server, fake) = old_build_left();
    let got = server.ensure().unwrap();
    assert!(matches!(got, Ensured::Started(_)), "{got:?}");
    let log = fake.log();
    assert_eq!(log[0], "run server stop 16", "{log:?}");
    assert_eq!(log[1], format!("wait-exit {PID} 5"), "{log:?}");
    assert!(log[2].starts_with("remove "), "{log:?}");
    let spawn = log.iter().position(|l| l == "spawn detached").unwrap();
    assert!(spawn > 2, "{log:?}");
    assert!(!log.iter().any(|l| l.starts_with("kill")), "{log:?}");
    assert_eq!(
        fake.record(),
        Some(record_of(PID, START)),
        "the new server's"
    );
    // The stop-only path stops it the same way and starts nothing.
    let (server, fake) = old_build_left();
    assert_eq!(server.stop_found(), Ok(StopFound::Stopped));
    let log = fake.log();
    assert_eq!(
        log[..2],
        [
            "run server stop 16".to_string(),
            format!("wait-exit {PID} 5")
        ]
    );
    assert!(
        !log.iter()
            .any(|l| l.starts_with("kill") || l.starts_with("spawn")),
        "{log:?}"
    );
    assert_eq!(fake.record(), None);
}

#[test]
fn an_earlier_builds_server_the_record_doesnt_name_is_refused_and_left_alone() {
    for record in [
        None,
        Some(record_of(PID, START + 1)),
        Some(record_of(99, 5)),
        Some("{".to_string()),
    ] {
        let (server, fake) = left();
        fake.w().same_file = false;
        if let Some(r) = &record {
            fake.set_record(r);
        }
        let got = not_ours(server.ensure());
        assert!(
            got.contains(OLD_BUILD) && got.contains("end process 4242"),
            "{record:?}: {got}"
        );
        untouched(&fake);
        let got = not_ours(server.stop_found());
        assert!(got.contains(OLD_BUILD), "{record:?}: {got}");
        untouched(&fake);
        assert_eq!(fake.record(), record);
    }
}

#[test]
fn an_earlier_builds_server_that_wont_stop_is_refused_and_nothing_starts() {
    let fails = |w: &mut World| w.stop_fails = true;
    let ignores = |w: &mut World| w.stop_works = false;
    let sockets_stay = |w: &mut World| w.stop_leaves_sockets = true;
    for (spoil, says) in [
        (fails as Change, "its stop failed"),
        (ignores, "still ran 5s after its stop"),
        (sockets_stay, "its sockets are still there"),
    ] {
        for stop_only in [false, true] {
            let (server, fake) = old_build_left();
            spoil(&mut fake.w());
            let got = match stop_only {
                false => not_ours(server.ensure()),
                true => not_ours(server.stop_found()),
            };
            assert!(
                got.contains(OLD_BUILD) && got.contains(says) && got.contains("4242"),
                "{says}: {got}"
            );
            let log = fake.log();
            assert_eq!(log[0], "run server stop 16", "{log:?}");
            assert!(
                !log.iter()
                    .any(|l| ["kill", "spawn", "remove", "write", "private"]
                        .iter()
                        .any(|p| l.starts_with(p))),
                "{says}: {log:?}"
            );
            assert_eq!(fake.record(), Some(record_of(PID, START)), "{says}");
        }
    }
}

#[test]
fn a_replaced_server_running_another_program_is_refused_as_before() {
    let (server, fake) = old_build_left();
    fake.w().procs.get_mut(&PID).unwrap().image = "/usr/local/bin/herdr".into();
    let got = not_ours(server.ensure());
    assert!(
        got.contains("4242 runs /usr/local/bin/herdr, not the bundled build"),
        "{got}"
    );
    untouched(&fake);
    // The helper gone (not replaced) is the old refusal, with nothing stopped.
    let (server, fake) = old_build_left();
    fake.w().kernel = None;
    assert_eq!(not_ours(server.ensure()), MOVED);
    untouched(&fake);
}

/// A server this run holds whose file was replaced is refused as moved: only a start stops it.
#[test]
fn a_held_server_whose_file_was_replaced_is_refused_not_stopped() {
    let (server, fake) = started();
    fake.w().same_file = false;
    assert_eq!(not_ours(server.status()), MOVED);
    untouched(&fake);
}

// ---- stopping -------------------------------------------------------------------

#[test]
fn a_stop_asks_the_server_waits_for_it_and_forgets_it() {
    let (server, fake) = started();
    server.stop().unwrap();
    let log = fake.log();
    assert_eq!(log[0], "run server stop 16");
    assert!(!log.iter().any(|l| l.starts_with("kill")), "{log:?}");
    assert_eq!(fake.record(), None);
    assert!(server.last_stop().unwrap().process_gone);
    assert_eq!(server.stop(), Ok(()), "nothing more to stop");
}

#[test]
fn a_stop_the_server_ignores_ends_the_process_that_passed() {
    let (server, fake) = started();
    fake.w().stop_works = false;
    server.stop().unwrap();
    let log = fake.log();
    assert_eq!(log[0], "run server stop 16");
    assert_eq!(log[1], format!("kill {PID} {START} {BIN}"));
    assert_eq!(fake.record(), None);
}

#[test]
fn a_stop_whose_kill_is_refused_or_does_nothing_says_so_and_keeps_the_record() {
    let refuse = |w: &mut World| w.kill = Err("not the one meant".into());
    let nothing = |w: &mut World| w.kill_works = false;
    let unreadable = |w: &mut World| w.kernel = None;
    for (spoil, late) in [
        (refuse as Change, false),
        (nothing, false),
        (unreadable, true),
    ] {
        let (server, fake) = started();
        fake.w().stop_works = false;
        match late {
            // Only once the check has passed.
            true => fake.w().at_sleep = Some(spoil),
            false => spoil(&mut fake.w()),
        }
        assert!(why(server.stop()).contains("4242"));
        assert_eq!(fake.record(), Some(record_of(PID, START)));
        assert!(!server.last_stop().unwrap().process_gone);
        assert!(fake.w().procs.contains_key(&PID));
    }
}

/// "Ended" is gone, or another process on that PID; an unreadable program is neither.
#[test]
fn a_stop_is_done_only_when_the_process_is_gone() {
    let (server, fake) = started();
    fake.w().stop_works = false;
    fake.w().kill = Err("no".into());
    fake.w().at_sleep = Some(|w| w.procs.get_mut(&PID).unwrap().image.clear());
    assert!(why(server.stop()).contains("ending 4242"));
    let (server, fake) = started();
    fake.w().stop_works = false;
    fake.w().at_sleep = Some(|w| {
        w.procs.insert(PID, alive(START + 9));
    });
    server.stop().unwrap();
    assert!(!fake.log().iter().any(|l| l.starts_with("kill")));
}

#[test]
fn stop_installed_finds_stops_or_refuses_what_runs_in_the_home() {
    let (server, fake) = server(ServerLife::Detached);
    assert_eq!(server.stop_found(), Ok(StopFound::NothingRan));
    untouched(&fake);
    let (server, fake) = left();
    assert_eq!(server.stop_found(), Ok(StopFound::Stopped));
    assert!(fake.log().contains(&"run server stop 16".to_string()));
    assert_eq!(server.stop_found(), Ok(StopFound::NothingRan));
    let (server, fake) = started();
    assert_eq!(server.stop_found(), Ok(StopFound::Stopped));
    assert_eq!(fake.record(), None);
}

// ---- panes ----------------------------------------------------------------------

#[test]
fn a_plain_shell_opens_only_in_a_lane_spelled_exactly_with_the_homes_variables() {
    let (server, fake) = started();
    let pane = server
        .create(Path::new("/t/repos/proj"), &pane_vars(), None)
        .unwrap();
    assert!(server.owned().owns_pane(&pane.pane_id));
    let run = fake
        .log()
        .into_iter()
        .find(|l| l.contains("workspace"))
        .unwrap();
    assert!(run.contains("--cwd /t/repos/proj --env KEITORA_PANE=1 --env KEITORA_HOME=/t/kh"));
    assert!(!run.contains("PATH="), "{run}");
    fake.w().log.clear();
    for bad in [
        "/t/repos/Proj",
        "/t/repos",
        "/t/repos/proj/sub",
        "/Users",
        "/t/repos/../repos/proj",
    ] {
        assert!(why(server.create(Path::new(bad), &pane_vars(), None)).contains(bad));
    }
    assert!(server
        .create(Path::new("/t/repos/proj"), &[], None)
        .is_err());
    untouched(&fake);
}

/// A plain shell for a CLI's update may open in the user's home, never an agent, and only
/// there.
#[test]
fn an_update_pane_opens_in_the_users_home_with_the_homes_variables() {
    let (server, fake) = started();
    let home = Path::new("/Users/x");
    let exe = Path::new("/usr/local/bin/claude");
    assert!(server.create(home, &pane_vars(), Some(exe)).is_err());
    assert!(server.create(home, &[], None).is_err());
    untouched(&fake);
    server.create(home, &pane_vars(), None).unwrap();
    let run = fake
        .log()
        .into_iter()
        .find(|l| l.contains("workspace"))
        .unwrap();
    assert!(
        run.ends_with("--cwd /Users/x --env KEITORA_PANE=1 --env KEITORA_HOME=/t/kh 10"),
        "{run}"
    );
}

#[test]
fn a_lane_folder_must_be_plain_and_a_bad_user_home_only_loses_the_update_pane() {
    let vars = vars();
    for bad in ["proj", "/t/../proj", "/t/a\nb"] {
        let mut s = spec(Path::new(DATA), &vars, ServerLife::Detached);
        s.allowed = vec![bad.into()];
        assert!(why(ServerHome::live_shell(quiet_gate, s)).contains("plain absolute path"));
    }
    let mut s = spec(Path::new(DATA), &vars, ServerLife::Detached);
    s.update_home = Some("Users/x".into());
    let home = ServerHome::live_shell(quiet_gate, s).unwrap();
    assert_eq!(home.scope().agents.update_home, None);
    let home = ServerHome::live_shell(
        quiet_gate,
        spec(Path::new(DATA), &vars, ServerLife::Detached),
    );
    assert_eq!(
        home.unwrap().scope().agents.update_home.as_deref(),
        Some(Path::new("/Users/x"))
    );
}

#[test]
fn a_lane_is_refused_without_a_clear_gate_and_makes_no_create() {
    let vars = vars();
    let s = spec(Path::new(DATA), &vars, ServerLife::Detached);
    let gate = || Ok(LiveGate::new(Arc::new(crate::server::live_fakes::Unread)));
    let home = ServerHome::live_shell(gate, s).unwrap();
    let fake = Fake::new(&home);
    let server = Server::new(home, fake.clone());
    server.ensure().unwrap();
    fake.w().log.clear();
    assert!(server
        .create(Path::new("/t/repos/proj"), &pane_vars(), None)
        .is_err());
    untouched(&fake);
}

#[test]
fn a_lane_under_a_live_pane_is_refused_with_the_gates_text_and_runs_nothing() {
    use crate::server::live_fakes::{pane, FakePeers};
    let vars = vars();
    let s = spec(Path::new(DATA), &vars, ServerLife::Detached);
    let mut live = FakePeers::healthy();
    live.live.panes = Ok((1, vec![pane("p7", Some("/t/repos/proj/src"))]));
    let home = ServerHome::live_shell(|| Ok(LiveGate::new(Arc::new(live))), s).unwrap();
    let fake = Fake::new(&home);
    let server = Server::new(home, fake.clone());
    server.ensure().unwrap();
    fake.w().log.clear();
    let says = why(server.create(Path::new("/t/repos/proj"), &pane_vars(), None));
    assert_eq!(says, "the live herdr already has a pane there (p7)");
    untouched(&fake);
}

#[test]
fn a_foreign_pane_is_not_taken_back_nor_reached() {
    let (server, fake) = left();
    fake.w().panes = vec![("p1".into(), "t1".into()), ("p2".into(), "t2".into())];
    server.ensure().unwrap();
    let r = server
        .adopt_panes(&[("p1", "t1"), ("p2", "other"), ("p9", "t9")])
        .unwrap();
    assert_eq!(r.adopted.len(), 1);
    assert_eq!(r.lost, ["p2", "p9"]);
    fake.w().log.clear();
    assert!(server.send_text("p2", "x").is_err());
    assert!(server.close("p2").is_err());
    assert!(server.read("p2", 5).is_err());
    untouched(&fake);
    let port = server.stream_port();
    drop(port);
    // A server this run started has no pane to take back.
    let (server, _) = started();
    assert!(server.adopt_panes(&[("p1", "t1")]).is_err());
}

#[test]
fn the_exit_signal_waits_on_the_very_process() {
    let (server, fake) = server(ServerLife::Detached);
    assert!(server.exit_signal().is_err());
    server.ensure().unwrap();
    let rx = server.exit_signal().unwrap();
    assert!(rx.try_recv().is_err(), "it still runs");
    fake.w().crash();
    assert_eq!(rx.recv_blocking(), Ok(None));
    assert!(fake.log().contains(&format!("wait {PID} {START}")));
}

#[test]
fn a_started_server_is_logged_with_its_pid_home_and_socket() {
    let h = home(ServerLife::Detached);
    let started = Started {
        pid: 7,
        start_time: 1,
        version: None,
    };
    assert_eq!(
        started_log_line(&started, &h),
        format!(
            "managed server started: pid 7, version unknown, home {0}, socket {0}/k.sock",
            h.home().display()
        )
    );
}

#[test]
fn the_allowlist_reads_its_shapes_and_nothing_else() {
    assert_eq!(
        classify_call(&MacRules, &["server", "stop"]),
        Ok(ServerCall::Stop)
    );
    assert!(classify_call(
        &MacRules,
        &["workspace", "create", "--cwd", "/t/repos/proj"]
    )
    .is_ok());
    for bad in [
        &["server"][..],
        &["server", "live-handoff"],
        &["update"],
        &["session", "list"],
        &["workspace", "create", "--cwd", "-x"],
        &["pane", "run", "p1", "claude & exit"],
        &["pane", "run", "p1", "\"/b/claude\" & exit"],
        &["pane", "run", "p1", "exec '/b/claude'; ls"],
        &["pane", "run", "-p1", "exec '/b/claude'"],
    ] {
        assert!(classify_call(&MacRules, bad).is_err(), "{bad:?}");
    }
}
