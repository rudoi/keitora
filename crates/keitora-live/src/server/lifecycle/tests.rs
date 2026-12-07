use std::collections::BTreeMap;
use std::ffi::OsStr;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::Weak;

use keitora_core::run::DataLayout;

use super::*;
use crate::server::agent::*;
use crate::server::isolation::{client_socket_for, CpuSample, ExitWaiter, Peer};
use crate::server::lifecycle::test_support::{launch_text, position, BUILD, FP, OTHER_FP};
use crate::server::platform::WindowsRules;

const BIN: &str = r"C:\Program Files\Keitora\herdr\keitora-herdr.exe";
const PID: u32 = 4242;

fn os(pairs: &[(&str, &str)]) -> Vec<(OsString, OsString)> {
    pairs
        .iter()
        .map(|(k, v)| (OsString::from(k), OsString::from(v)))
        .collect()
}

fn vars() -> Vec<(OsString, OsString)> {
    os(&[
        ("USERPROFILE", r"C:\Users\x"),
        ("SystemRoot", r"C:\Windows"),
        ("XDG_CONFIG_HOME", r"C:\Users\x\.config"),
        ("HERDR_SOCKET_PATH", r"C:\elsewhere.sock"),
    ])
}

/// A Test home's root in a temp folder: the run's data folder in `data`, the lanes in
/// `repos`, and the user's own CLI as `tools\claude.exe` (an empty file, never run).
struct Sb {
    dir: tempfile::TempDir,
    root: PathBuf,
}

impl Sb {
    fn data(&self) -> PathBuf {
        self.root.join("data")
    }
}

fn test_home() -> Sb {
    let dir = tempfile::tempdir().unwrap();
    let th = keitora_test_home::TestHome::bare(&dir.path().join("th")).unwrap();
    let root = th.root().to_path_buf();
    std::fs::create_dir_all(root.join("tools")).unwrap();
    std::fs::write(root.join("tools").join("claude.exe"), "").unwrap();
    Sb { dir, root }
}

/// The app's server settings for the run's data folder `data`: the bundled build in its
/// default home `<data>\live-herdr\herdr`, in a kill-on-close Job, the panes on the stock
/// environment.
fn settings_in(data: &Path) -> ServerSettings {
    ServerSettings {
        bin: BIN.into(),
        home: DataLayout::new(data).root.join("herdr"),
        api_socket: None,
        client_socket: None,
        life: ServerLife::KillOnClose,
        pane_env: PaneEnv::Stock,
    }
}

/// The home's spec: its lanes are `<root>\repos` and `<root>\repos\proj`.
fn home_spec<'a>(
    root: &Path,
    data: &'a Path,
    vars: &'a [(OsString, OsString)],
) -> LiveShellSpec<'a> {
    LiveShellSpec {
        rules: &WindowsRules,
        server: settings_in(data),
        data_dir: data,
        allowed: vec![root.join("repos"), root.join("repos").join("proj")],
        live: &[],
        vars,
        pane_vars: real_pane_vars(),
        app_dir: None,
        update_home: None,
        cli_dir: None,
        login_path: None,
    }
}

fn home_at(root: &Path) -> Result<ServerHome, ServerError> {
    home_with(root, &vars())
}

fn home_with(root: &Path, vars: &[(OsString, OsString)]) -> Result<ServerHome, ServerError> {
    let data = root.join("data");
    ServerHome::live_shell(quiet_gate, home_spec(root, &data, vars))
}

/// The pane variables every pane of the home carries.
fn pane_env() -> Vec<(String, OsString)> {
    real_pane_vars()
}

fn is_refused<T: fmt::Debug>(r: Result<T, ServerError>) -> bool {
    matches!(r, Err(ServerError::Refused(_)))
}

// ---- fakes --------------------------------------------------------------------

#[derive(Default)]
struct ProcState {
    exited: Option<i32>,
    in_job: bool,
    terminated: bool,
}

struct FakeProc {
    pid: u32,
    state: Arc<Mutex<ProcState>>,
    log: Arc<Mutex<Vec<String>>>,
}

impl ServerProcess for FakeProc {
    fn pid(&self) -> u32 {
        self.pid
    }
    /// Blocks until the process exits (its code) or its Job is ended (no code), as a wait
    /// on the real process handle does; gives up after a while so no test thread lingers.
    fn exit_waiter(&self) -> io::Result<ExitWaiter> {
        let state = Arc::clone(&self.state);
        Ok(Box::new(move || {
            let deadline = std::time::Instant::now() + Duration::from_secs(30);
            loop {
                {
                    let s = state.lock().unwrap();
                    if s.exited.is_some() {
                        return s.exited;
                    }
                    if s.terminated {
                        return None;
                    }
                }
                if std::time::Instant::now() > deadline {
                    return None;
                }
                std::thread::sleep(Duration::from_millis(5));
            }
        }))
    }
    fn try_wait(&mut self) -> io::Result<Option<i32>> {
        let s = self.state.lock().unwrap();
        Ok(if s.terminated { Some(1) } else { s.exited })
    }
    fn wait_exit(&mut self, _: Duration) -> io::Result<Option<i32>> {
        self.try_wait()
    }
    fn terminate_job(&mut self) -> io::Result<()> {
        self.log.lock().unwrap().push("terminate_job".into());
        self.state.lock().unwrap().terminated = true;
        Ok(())
    }
    fn job_pids(&self) -> io::Result<Vec<u32>> {
        let s = self.state.lock().unwrap();
        Ok(if s.in_job && !s.terminated {
            vec![self.pid]
        } else {
            vec![]
        })
    }
    fn cpu(&self) -> io::Result<CpuSample> {
        Ok(CpuSample::default())
    }
}

/// Fake OS: records every event in order, and every herdr call.
struct Fake {
    log: Arc<Mutex<Vec<String>>>,
    calls: Mutex<Vec<Vec<String>>>,
    files: Mutex<BTreeMap<String, String>>,
    probes: Mutex<BTreeMap<String, EndpointProbe>>,
    pipe_pid: Mutex<Option<u32>>,
    image: Mutex<String>,
    state: Arc<Mutex<ProcState>>,
    status: Mutex<Option<String>>,
    marker_pid: Mutex<Option<u32>>,
    spawned_env: Mutex<Vec<(String, String)>>,
    spawned_args: Mutex<Vec<String>>,
    panes: Mutex<Vec<(String, String)>>,
    next: AtomicU32,
    api: String,
    /// Called with "run" or "sleep" from inside those ops (to look at the server then).
    probe: Mutex<Option<Probe>>,
    /// The spawn writes no markers; the first wait does.
    late_markers: AtomicBool,
    /// What `pane read` prints.
    read_text: Mutex<String>,
    /// What `pane process-info` prints.
    process_info: Mutex<String>,
    /// Images of processes other than the server, by pid.
    images: Mutex<BTreeMap<u32, String>>,
    /// Every folder created, in order.
    dirs: Mutex<Vec<PathBuf>>,
    /// The stdin of each call that had one, in order.
    inputs: Mutex<Vec<Vec<u8>>>,
    /// The server process's creation time, when not its PID.
    started_at: Mutex<Option<u64>>,
}

type Probe = Box<dyn Fn(&str) + Send + Sync>;

impl Fake {
    fn new(home: &ServerHome) -> Arc<Self> {
        Arc::new(Self {
            log: Arc::default(),
            calls: Mutex::default(),
            files: Mutex::default(),
            probes: Mutex::default(),
            pipe_pid: Mutex::default(),
            image: Mutex::new(BIN.into()),
            state: Arc::default(),
            status: Mutex::default(),
            marker_pid: Mutex::default(),
            spawned_env: Mutex::default(),
            spawned_args: Mutex::default(),
            panes: Mutex::default(),
            next: AtomicU32::new(1),
            api: home.sockets().api.to_string_lossy().into_owned(),
            probe: Mutex::default(),
            late_markers: AtomicBool::new(false),
            read_text: Mutex::new("line one\nline two\n".into()),
            process_info: Mutex::new(
                r#"{"result":{"type":"pane_process_info","process_info":{"pane_id":"p1",
                   "shell_pid":10,"foreground_processes":[{"pid":11},{"pid":12}]}}}"#
                    .into(),
            ),
            images: Mutex::default(),
            dirs: Mutex::default(),
            inputs: Mutex::default(),
            started_at: Mutex::default(),
        })
    }

    fn poke(&self, what: &str) {
        if let Some(p) = self.probe.lock().unwrap().as_ref() {
            p(what);
        }
    }

    fn write_markers(&self) {
        let marker = format!("{}:1", self.marker_pid.lock().unwrap().unwrap_or(PID));
        let mut files = self.files.lock().unwrap();
        files.insert(normalize_path(&self.api), marker.clone());
        let client = client_socket_for(Path::new(&self.api));
        files.insert(normalize_path(&client.to_string_lossy()), marker);
    }

    fn calls(&self) -> Vec<Vec<String>> {
        self.calls.lock().unwrap().clone()
    }

    fn log(&self) -> Vec<String> {
        self.log.lock().unwrap().clone()
    }

    fn file(&self, p: &Path) -> Option<String> {
        self.files
            .lock()
            .unwrap()
            .get(&normalize_path(&p.to_string_lossy()))
            .cloned()
    }

    /// Put a file there, as something other than the server module did.
    fn put(&self, p: &Path, text: &str) {
        self.files
            .lock()
            .unwrap()
            .insert(normalize_path(&p.to_string_lossy()), text.into());
    }

    fn status_json(&self) -> String {
        self.status.lock().unwrap().clone().unwrap_or_else(|| {
            serde_json::json!({
                "running": true, "version": "0.9.5", "protocol": 22, "socket": self.api,
                "capabilities": {"detached_server_daemon": false}
            })
            .to_string()
        })
    }
}

impl ServerOps for Fake {
    fn endpoint_probe(&self, name: &str) -> EndpointProbe {
        self.probes
            .lock()
            .unwrap()
            .get(name)
            .copied()
            .unwrap_or(EndpointProbe::Absent)
    }
    fn endpoint_peer(&self, _: &str) -> Option<Peer> {
        let pid = *self.pipe_pid.lock().unwrap();
        pid.map(|pid| Peer { pid, uid: None })
    }
    fn process(&self, pid: u32) -> Option<ProcessFacts> {
        if let Some(image) = self.images.lock().unwrap().get(&pid) {
            return Some(ProcessFacts {
                alive: !image.is_empty(),
                image: image.clone(),
                start_time: u64::from(pid),
                uid: None,
            });
        }
        let alive = {
            let s = self.state.lock().unwrap();
            !s.terminated && s.exited.is_none()
        };
        Some(ProcessFacts {
            alive,
            image: self.image.lock().unwrap().clone(),
            start_time: self.started_at.lock().unwrap().unwrap_or(u64::from(pid)),
            uid: None,
        })
    }
    fn read_file(&self, p: &Path) -> io::Result<String> {
        self.file(p).ok_or_else(|| io::ErrorKind::NotFound.into())
    }
    fn write_file(&self, p: &Path, text: &str) -> io::Result<()> {
        self.log
            .lock()
            .unwrap()
            .push(format!("write {}", p.display()));
        self.files
            .lock()
            .unwrap()
            .insert(normalize_path(&p.to_string_lossy()), text.into());
        Ok(())
    }
    fn replace_file(&self, p: &Path, text: &str) -> io::Result<()> {
        self.log
            .lock()
            .unwrap()
            .push(format!("replace {}", p.display()));
        self.files
            .lock()
            .unwrap()
            .insert(normalize_path(&p.to_string_lossy()), text.into());
        Ok(())
    }
    fn create_dir_all(&self, p: &Path) -> io::Result<()> {
        self.log
            .lock()
            .unwrap()
            .push(format!("mkdir {}", p.display()));
        self.dirs.lock().unwrap().push(p.to_path_buf());
        Ok(())
    }
    fn remove(&self, p: &Path) -> io::Result<()> {
        self.log
            .lock()
            .unwrap()
            .push(format!("remove {}", p.display()));
        self.files
            .lock()
            .unwrap()
            .remove(&normalize_path(&p.to_string_lossy()));
        Ok(())
    }
    fn spawn_kill_on_close(
        &self,
        cmd: Command,
        _: &Path,
    ) -> Result<Box<dyn ServerProcess>, IsolationError> {
        self.log.lock().unwrap().push("spawn".into());
        *self.spawned_args.lock().unwrap() = cmd
            .get_args()
            .map(|a| a.to_string_lossy().into_owned())
            .collect();
        *self.spawned_env.lock().unwrap() = cmd
            .get_envs()
            .filter_map(|(k, v)| {
                Some((
                    k.to_string_lossy().into_owned(),
                    v?.to_string_lossy().into_owned(),
                ))
            })
            .collect();
        if !self.late_markers.load(Ordering::SeqCst) {
            self.write_markers();
        }
        *self.pipe_pid.lock().unwrap() = Some(PID);
        *self.state.lock().unwrap() = ProcState {
            in_job: true,
            ..ProcState::default()
        };
        Ok(Box::new(FakeProc {
            pid: PID,
            state: self.state.clone(),
            log: self.log.clone(),
        }))
    }
    fn spawn_detached(&self, cmd: Command, _: &Path) -> Result<u32, IsolationError> {
        self.log.lock().unwrap().push("spawn_detached".into());
        *self.spawned_env.lock().unwrap() = cmd
            .get_envs()
            .filter_map(|(k, v)| {
                Some((
                    k.to_string_lossy().into_owned(),
                    v?.to_string_lossy().into_owned(),
                ))
            })
            .collect();
        if !self.late_markers.load(Ordering::SeqCst) {
            self.write_markers();
        }
        *self.pipe_pid.lock().unwrap() = Some(PID);
        *self.state.lock().unwrap() = ProcState::default();
        Ok(PID)
    }
    fn kill(&self, id: ProcessId, image: &Path) -> io::Result<()> {
        let pid = id.pid;
        self.log
            .lock()
            .unwrap()
            .push(format!("kill {pid} {}", image.display()));
        self.state.lock().unwrap().terminated = true;
        Ok(())
    }
    fn exit_waiter(&self, _: ProcessId) -> io::Result<ExitWaiter> {
        Ok(Box::new(|| Some(0)))
    }
    fn run_with_input(
        &self,
        cmd: Command,
        label: &str,
        deadline: Duration,
        input: &[u8],
    ) -> Result<RawOutput, HerdrError> {
        self.inputs.lock().unwrap().push(input.to_vec());
        self.log.lock().unwrap().push(format!("label {label}"));
        self.run(cmd, label, deadline)
    }
    fn run(&self, cmd: Command, _: &str, _: Duration) -> Result<RawOutput, HerdrError> {
        let args: Vec<String> = cmd
            .get_args()
            .map(|a| a.to_string_lossy().into_owned())
            .collect();
        self.log
            .lock()
            .unwrap()
            .push(format!("run {}", args.join(" ")));
        self.calls.lock().unwrap().push(args.clone());
        self.poke("run");
        let words: Vec<&str> = args.iter().map(String::as_str).collect();
        let stdout = match words.as_slice() {
            ["status", ..] => self.status_json(),
            ["pane", "list"] => {
                let panes: Vec<Value> = self
                    .panes
                    .lock()
                    .unwrap()
                    .iter()
                    .map(|(p, t)| serde_json::json!({"workspace_id": "w", "pane_id": p, "terminal_id": t}))
                    .collect();
                serde_json::json!({"result": {"panes": panes}}).to_string()
            }
            ["workspace", "create", ..] => {
                let n = self.next.fetch_add(1, Ordering::SeqCst);
                let (p, t) = (format!("p{n}"), format!("t{n}"));
                self.panes.lock().unwrap().push((p.clone(), t.clone()));
                serde_json::json!({"result": {"root_pane": {
                    "workspace_id": format!("w{n}"), "pane_id": p, "terminal_id": t}}})
                .to_string()
            }
            ["pane", "read", ..] => self.read_text.lock().unwrap().clone(),
            ["pane", "process-info", ..] => self.process_info.lock().unwrap().clone(),
            _ => r#"{"result":{}}"#.into(),
        };
        Ok(RawOutput {
            success: true,
            code: Some(0),
            stdout,
            stderr: String::new(),
        })
    }
    fn sleep(&self, _: Duration) {
        self.poke("sleep");
        if self.late_markers.load(Ordering::SeqCst) {
            self.write_markers();
        }
    }
}

fn server() -> (Sb, Arc<Fake>, Server) {
    let sb = test_home();
    let home = home_at(&sb.root).unwrap();
    let fake = Fake::new(&home);
    let server = Server::new(home, fake.clone());
    (sb, fake, server)
}

/// A server on the fake OS in a Test home, for other modules' tests: the home's folder
/// (kept while it lives), the server, a lane it may open panes in and the pane variables
/// every pane carries.
pub(crate) struct FakeServer {
    _home: Sb,
    pub(crate) server: Server,
    pub(crate) lane: PathBuf,
    pub(crate) pane_env: Vec<(String, OsString)>,
}

/// A fresh [`FakeServer`], not started.
pub(crate) fn fake_server() -> FakeServer {
    let (sb, _, server) = server();
    let lane = sb.root.join("repos");
    FakeServer {
        _home: sb,
        server,
        lane,
        pane_env: pane_env(),
    }
}

/// A started server with one pane, made for [`agent`]; the record starts empty.
fn started_with_pane() -> (Sb, Arc<Fake>, Server, String) {
    let (sb, fake, server) = server();
    assert_eq!(
        server.ensure().map(Ensured::into_started).map(|s| s.pid),
        Ok(PID)
    );
    let pane = server
        .create(&sb.root.join("repos"), &pane_env(), Some(&agent(&sb)))
        .unwrap();
    fake.calls.lock().unwrap().clear();
    fake.log.lock().unwrap().clear();
    (sb, fake, server, pane.pane_id)
}

/// The user's own CLI.
fn agent(sb: &Sb) -> PathBuf {
    sb.root.join("tools").join("claude.exe")
}

// ---- the home -----------------------------------------------------------------

#[test]
fn the_config_turns_restore_off_and_runs_cmd() {
    let text = server_config(Path::new(r"C:\Windows\System32\cmd.exe"));
    assert!(text.contains("onboarding = false"));
    assert!(text.contains("version_check = false\nmanifest_check = false"));
    assert!(text.contains("[terminal]\ndefault_shell = 'C:\\Windows\\System32\\cmd.exe'"));
    assert!(text.contains("[session]\nresume_agents_on_restore = false"));
}

#[test]
fn the_home_lives_in_the_data_folder_with_a_scrubbed_env() {
    let sb = test_home();
    let mut v = vars();
    v.extend(os(&[
        ("KEITORA_DATA_DIR", r"D:\scratch\data"),
        ("KEITORA_PANE", "1"),
        ("GIT_DIR", r"D:\repos\proj\.git"),
        ("HERDR_PANE_ID", "w1:p1"),
    ]));
    let home = home_with(&sb.root, &v).unwrap();
    let layout = DataLayout::new(&sb.data());
    assert_eq!(home.root(), layout.root);
    assert_eq!(home.home(), layout.herdr_home);
    let app = layout.herdr_home.join("config").join("keitora-herdr");
    assert_eq!(home.sockets().api, app.join("herdr.sock"));
    assert_eq!(home.sockets().client, app.join("herdr-client.sock"));
    assert_eq!(home.config_path(), app.join("config.toml"));
    assert_eq!(
        home.session_paths(),
        [
            app.join("session.json"),
            app.join("session-history.json"),
            app.join("session-snapshots"),
        ]
    );
    assert_eq!(home.shell(), Path::new(r"C:\Windows\System32\cmd.exe"));
    let cmd = home.command(&["pane".into(), "list".into()]).unwrap();
    let envs: Vec<(String, String)> = cmd
        .get_envs()
        .filter_map(|(k, v)| {
            Some((
                k.to_string_lossy().into_owned(),
                v?.to_string_lossy().into_owned(),
            ))
        })
        .collect();
    let get = |k: &str| {
        envs.iter()
            .find(|(n, _)| n == k)
            .map(|(_, v)| PathBuf::from(v))
    };
    assert_eq!(get("HERDR_SOCKET_PATH"), Some(app.join("herdr.sock")));
    assert_eq!(get("HERDR_CONFIG_PATH"), Some(app.join("config.toml")));
    // No Keitora home of its own, and the user's XDG dirs for the panes.
    assert_eq!(get("KEITORA_HOME"), None);
    assert_eq!(
        get("KEITORA_PANE_XDG_CONFIG_HOME"),
        Some(PathBuf::from(r"C:\Users\x\.config"))
    );
    let removed = &home.env().remove;
    for k in [
        "KEITORA_DATA_DIR",
        "KEITORA_PANE",
        "GIT_DIR",
        "HERDR_PANE_ID",
    ] {
        assert!(
            removed.iter().any(|r| r.eq_ignore_ascii_case(k)),
            "{k} reaches the server: {removed:?}"
        );
    }
}

/// A pane launch's herdr paths come from the home's server, never the app's own: with the
/// parent's `HERDR_SOCKET_PATH` and `HERDR_CONFIG_PATH` pointing at a live herdr, a `pane
/// run` call and the server the panes inherit from both carry the home's.
#[test]
fn a_pane_launch_s_herdr_paths_point_inside_the_server_s_herdr_home() {
    let sb = test_home();
    let mut parent = vars();
    parent.extend(os(&[("HERDR_CONFIG_PATH", r"C:\live\herdr\config.toml")]));
    let home = home_with(&sb.root, &parent).unwrap();
    let herdr_home = home.home().to_path_buf();
    let typed = format!("\"{}\" & exit", agent(&sb).display());
    let run = home
        .command(&["pane".into(), "run".into(), "p1".into(), typed])
        .unwrap();
    let fake = Fake::new(&home);
    let server = Server::new(home.clone(), fake.clone());
    assert_eq!(
        server.ensure().map(Ensured::into_started).map(|s| s.pid),
        Ok(PID)
    );
    let spawned = fake.spawned_env.lock().unwrap().clone();
    let from_run: Vec<(String, String)> = run
        .get_envs()
        .filter_map(|(k, v)| {
            Some((
                k.to_string_lossy().into_owned(),
                v?.to_string_lossy().into_owned(),
            ))
        })
        .collect();
    for (what, env) in [("pane run", &from_run), ("server", &spawned)] {
        for key in ["HERDR_SOCKET_PATH", "HERDR_CONFIG_PATH"] {
            let found: Vec<&String> = env
                .iter()
                .filter(|(k, _)| k.eq_ignore_ascii_case(key))
                .map(|(_, v)| v)
                .collect();
            let [value] = found.as_slice() else {
                panic!("{what}: {key} set {} times", found.len());
            };
            assert!(
                Path::new(value.as_str()).starts_with(&herdr_home),
                "{what}: {key}={value} lies outside {}",
                herdr_home.display()
            );
            let theirs = parent
                .iter()
                .find(|(k, _)| k == key)
                .map(|(_, v)| v.to_string_lossy().into_owned());
            assert_ne!(
                Some(value.to_string()),
                theirs,
                "{what}: {key} is the parent's"
            );
        }
    }
}

// A live home spelled with its 8.3 short name (as `%TEMP%` is on some machines) is still
// the same folder. Where the volume makes no short names the two spellings are one.
#[test]
fn an_overlap_is_seen_through_a_short_name() {
    let tmp = tempfile::TempDir::new().unwrap();
    let long = tmp.path().join("a long folder name");
    std::fs::create_dir_all(long.join("inner")).unwrap();
    let short = PathBuf::from(keitora_tasks::short_path(&long.to_string_lossy()));
    assert!(overlaps(&WindowsRules, &short, &long.join("inner")));
    assert!(overlaps(&WindowsRules, &long.join("inner"), &short));
    assert!(overlaps(&WindowsRules, &short, &long));
    assert!(!overlaps(&WindowsRules, &short, &tmp.path().join("other")));
}

#[test]
fn the_home_refuses_live_homes_and_a_relative_data_folder() {
    let sb = test_home();
    let v = vars();
    let data = sb.data();
    let with_live = |live: &[PathBuf]| {
        ServerHome::live_shell(
            quiet_gate,
            LiveShellSpec {
                rules: &WindowsRules,
                live,
                ..home_spec(&sb.root, &data, &v)
            },
        )
    };
    let server_dir = DataLayout::new(&data).root;
    // A live home holding the server's folder, being its home, or lying inside that home.
    assert!(is_refused(with_live(&[sb.dir.path().to_path_buf()])));
    assert!(is_refused(with_live(&[server_dir.join("herdr")])));
    assert!(is_refused(with_live(&[server_dir.join("herdr").join("x")])));
    assert!(with_live(&[PathBuf::from(r"C:\Users\x\AppData\Local\com.keitora.other")]).is_ok());
    // %KEITORA_HOME% holding the data folder.
    let mut kh = vars();
    kh.push(("KEITORA_HOME".into(), sb.dir.path().into()));
    assert!(is_refused(home_with(&sb.root, &kh)));
    // A data folder that is no absolute drive path.
    let relative = PathBuf::from(r"relative\data");
    assert!(is_refused(ServerHome::live_shell(
        quiet_gate,
        home_spec(&sb.root, &relative, &v)
    )));
    // No SystemRoot: no cmd.exe for the panes.
    let mut no_root = vars();
    no_root.retain(|(k, _)| k != "SystemRoot");
    assert!(is_refused(home_with(&sb.root, &no_root)));
}

#[test]
fn the_home_refuses_the_user_herdr_and_keitora_folders() {
    for name in [".herdr", ".keitora"] {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join(name).join("th");
        std::fs::create_dir_all(&root).unwrap();
        let mut v = vars();
        v.retain(|(k, _)| k != "USERPROFILE");
        v.push(("USERPROFILE".into(), dir.path().into()));
        assert!(is_refused(home_with(&root, &v)), "{name}");
    }
}

#[test]
fn the_home_refuses_overlapping_the_bundled_folder() {
    let sb = test_home();
    let v = vars();
    let data = sb.data();
    let server_dir = DataLayout::new(&data).root;
    for bin in [
        server_dir.join("herdr").join("keitora-herdr.exe"),
        server_dir.join("keitora-herdr.exe"),
    ] {
        assert!(is_refused(ServerHome::live_shell(
            quiet_gate,
            LiveShellSpec {
                rules: &WindowsRules,
                server: ServerSettings {
                    bin,
                    ..settings_in(&data)
                },
                ..home_spec(&sb.root, &data, &v)
            },
        )));
    }
}

// ---- the allowlist ------------------------------------------------------------

#[test]
fn the_allowlist_reads_each_shape() {
    use ServerCall::*;
    fn c<'a>(a: &[&'a str]) -> Option<ServerCall<'a>> {
        classify_call(&WindowsRules, a).ok()
    }
    assert_eq!(c(&["status", "server", "--json"]), Some(Status));
    assert_eq!(c(&["pane", "list"]), Some(List));
    assert_eq!(c(&["agent", "list"]), Some(Agents));
    assert_eq!(c(&["server", "stop"]), Some(Stop));
    assert_eq!(c(&["pane", "close", "p1"]), Some(Close { pane: "p1" }));
    assert_eq!(
        c(&[
            "workspace",
            "create",
            "--cwd",
            r"C:\repos",
            "--env",
            "A=b",
            "--env",
            "C="
        ]),
        Some(Create {
            cwd: r"C:\repos",
            env: vec![("A", "b"), ("C", "")]
        })
    );
    assert_eq!(
        c(&["pane", "run", "p1", r#""C:\tools\claude.exe" & exit"#]),
        Some(Run {
            pane: "p1",
            typed: r#""C:\tools\claude.exe" & exit"#
        })
    );
    for bad in [
        &["server"][..],
        &["pane", "run", "p1", r"C:\tools\claude.exe"],
        &["pane", "run", "p1", r#""C:\tools\cla&ude.exe" & exit"#],
        // The bare path (no exit), or anything but the exact suffix after it.
        &["pane", "run", "p1", r#""C:\tools\claude.exe""#],
        &["pane", "run", "p1", r#""C:\tools\claude.exe" & del x"#],
        &[
            "pane",
            "run",
            "p1",
            r#""C:\tools\claude.exe" & exit & del x"#,
        ],
        &["pane", "run", "p1", "\"\""],
        &["pane", "run", "p1", "\"a\"", "x"],
        &["workspace", "create", "--cwd", r"C:\repos", "--env"],
        &["workspace", "create", "--cwd", r"C:\repos", "--env", "=b"],
        &[
            "workspace",
            "create",
            "--cwd",
            r"C:\repos",
            "--env",
            "noequals",
        ],
        &["workspace", "create", "--cwd", r"C:\repos", "--label", "x"],
        &[
            "pane", "read", "p1", "--source", "visible", "--format", "text",
        ],
        &["agent", "start", "a", "--kind", "claude", "--pane", "p1"],
        &["pane", "close", "--all"],
        &["agent", "list", "--all"],
        &["agent", "list", "p1"],
    ] {
        assert!(classify_call(&WindowsRules, bad).is_err(), "{bad:?}");
    }
}

#[test]
fn the_allowlist_reads_the_pane_io_shapes() {
    use ServerCall::*;
    fn c<'a>(a: &[&'a str]) -> Option<ServerCall<'a>> {
        classify_call(&WindowsRules, a).ok()
    }
    assert_eq!(
        c(&["pane", "send-text", "p1", "hello there"]),
        Some(SendText {
            pane: "p1",
            text: "hello there"
        })
    );
    for key in ["Enter", "Escape", "C-c"] {
        assert_eq!(
            c(&["pane", "send-keys", "p1", key]),
            Some(SendKeys { pane: "p1", key })
        );
    }
    let read = |n: &'static str| {
        c(&[
            "pane", "read", "p1", "--source", "recent", "--format", "text", "--lines", n,
        ])
    };
    assert_eq!(
        read("1"),
        Some(Read {
            pane: "p1",
            lines: 1
        })
    );
    assert_eq!(
        read("2000"),
        Some(Read {
            pane: "p1",
            lines: 2000
        })
    );
    assert_eq!(
        c(&["pane", "process-info", "--pane", "p1"]),
        Some(ProcessInfo { pane: "p1" })
    );
    let max = "x".repeat(SEND_TEXT_MAX);
    assert!(matches!(
        c(&["pane", "send-text", "p1", &max]),
        Some(SendText { .. })
    ));
    // Past plain text's rules, a paste chunk: markers at its ends, `\n` between, 12 KiB.
    let start = keitora_term::paste::BRACKET_START;
    let end = keitora_term::paste::BRACKET_END;
    let over_plain = "x".repeat(SEND_TEXT_MAX + 1);
    let whole = format!("{start}a\nb{end}");
    let opening = format!("{start}-a\n");
    let closing = format!("b\n{end}");
    for chunk in [
        whole.as_str(),
        &opening,
        "middle\ntext",
        &closing,
        end,
        &over_plain,
    ] {
        assert_eq!(
            c(&["pane", "send-text", "p1", chunk]),
            Some(PasteChunk { pane: "p1", chunk }),
            "{chunk:?}"
        );
    }
    assert_eq!(
        c(&[
            "agent",
            "prompt",
            "p1",
            "--stdin",
            "--require-idle",
            "--multiline-needs-bracketed-paste"
        ]),
        Some(AgentPrompt { pane: "p1" })
    );
    for bad in [
        &["agent", "prompt", "p1", "--stdin"][..],
        &["agent", "prompt", "p1", "hello"],
        &[
            "agent",
            "prompt",
            "-p1",
            "--stdin",
            "--require-idle",
            "--multiline-needs-bracketed-paste",
        ],
    ] {
        assert!(classify_call(&WindowsRules, bad).is_err(), "{bad:?}");
    }
    let over_chunk = "x".repeat(keitora_term::stream::herdr_paste::PASTE_CHUNK_MAX + 1);
    let inner_marker = format!("a{start}b");
    let leading_end = format!("{end}a");
    for bad in [
        &["pane", "send-text", "p1", over_chunk.as_str()][..],
        &["pane", "send-text", "p1", inner_marker.as_str()],
        &["pane", "send-text", "p1", leading_end.as_str()],
        &["pane", "send-text", "p1", "a\x03"],
        &["pane", "send-text", "p1", "-a\nb"],
        &["pane", "send-text", "p1", ""],
        &["pane", "send-text", "p1", "-rf"],
        &["pane", "send-text", "p1", "a\u{1b}[2J"],
        &["pane", "send-text", "p1", "a\rb"],
        &["pane", "send-text", "-p1", "a"],
        &["pane", "send-text", "p1", "a", "b"],
        &["pane", "send-keys", "p1", "Tab"],
        &["pane", "send-keys", "p1", "enter"],
        &["pane", "send-keys", "p1", "Enter", "Enter"],
        &["pane", "send-keys", "p1"],
        &[
            "pane", "read", "p1", "--source", "recent", "--format", "text", "--lines", "0",
        ],
        &[
            "pane", "read", "p1", "--source", "recent", "--format", "text", "--lines", "2001",
        ],
        &[
            "pane", "read", "p1", "--source", "recent", "--format", "text", "--lines", "+5",
        ],
        &[
            "pane", "read", "p1", "--source", "recent", "--format", "text",
        ],
        &[
            "pane", "read", "p1", "--source", "visible", "--format", "text", "--lines", "5",
        ],
        &[
            "pane", "read", "p1", "--source", "recent", "--format", "ansi", "--lines", "5",
        ],
        &["pane", "process-info", "p1"],
        &["pane", "process-info", "--pane", "-p1"],
        &["pane", "process-info", "--pane", "p1", "x"],
    ] {
        assert!(classify_call(&WindowsRules, bad).is_err(), "{bad:?}");
    }
}

#[test]
fn a_resume_id_is_a_safe_session_id_of_at_most_64_bytes() {
    for ok in ["a", "0a1B-2c", "a_b", "9-_-x", &*"a".repeat(RESUME_ID_MAX)] {
        assert!(resume_id(ok), "{ok:?}");
    }
    let long = "a".repeat(RESUME_ID_MAX + 1);
    let mut bad = vec!["", "-x", "_x", "a b", "a.b", "a\nb", "é", long.as_str()];
    let metas: Vec<String> = AGENT_METACHARS.iter().map(|c| format!("a{c}b")).collect();
    bad.extend(metas.iter().map(String::as_str));
    for b in bad {
        assert!(!resume_id(b), "{b:?}");
    }
}

#[test]
fn the_general_allowlist_and_the_live_client_refuse_the_server_shapes() {
    let run = ["pane", "run", "p1", r#""C:\tools\claude.exe" & exit"#];
    let resume = [
        "pane",
        "run",
        "p1",
        r#""C:\tools\codex.exe" resume id & exit"#,
    ];
    let create = ["workspace", "create", "--cwd", r"C:\repos", "--env", "A=b"];
    let stop = ["server", "stop"];
    let text = ["pane", "send-text", "p1", "hi"];
    let keys = ["pane", "send-keys", "p1", "Enter"];
    let info = ["pane", "process-info", "--pane", "p1"];
    for shape in [&run[..], &resume, &create, &stop, &text, &keys, &info] {
        assert!(crate::server::owned::classify(shape).is_err(), "{shape:?}");
    }
    // The live client refuses before building a process, so a bogus binary is never run.
    let live = crate::server::herdr::LiveReadOnly::over(HerdrEnv {
        exe: r"C:\nowhere\herdr.exe".into(),
        home: r"C:\nowhere".into(),
        set: vec![],
        remove: vec![],
    });
    // `pane read` is a shape the general allowlist takes (behind its own pane ownership);
    // the live client refuses it with the rest.
    let read = [
        "pane", "read", "p1", "--source", "recent", "--format", "text", "--lines", "5",
    ];
    for shape in [
        &run[..],
        &resume,
        &create,
        &stop,
        &["pane", "close", "p1"],
        &text,
        &keys,
        &info,
        &read,
    ] {
        let args: Vec<String> = shape.iter().map(|s| s.to_string()).collect();
        assert!(
            matches!(
                crate::server::herdr::Runner::run(&live, &args, Duration::from_secs(1)),
                Err(HerdrError::Refused(_))
            ),
            "{shape:?}"
        );
    }
}

// ---- start --------------------------------------------------------------------

#[test]
fn a_start_after_a_crash_ignores_the_dead_server_s_markers() {
    for life in [ServerLife::KillOnClose, ServerLife::Detached] {
        let (_sb, fake, server) = server_living(life);
        let home = server.home().clone();
        // A crashed server left both markers naming it; nothing answers its pipes.
        *fake.marker_pid.lock().unwrap() = Some(PID + 1);
        fake.write_markers();
        *fake.marker_pid.lock().unwrap() = None;
        assert_eq!(
            server.ensure().map(Ensured::into_started).map(|s| s.pid),
            Ok(PID),
            "{life:?}"
        );
        let log = fake.log();
        let spawn = log.iter().position(|e| e.starts_with("spawn")).unwrap();
        for marker in [&home.sockets().api, &home.sockets().client] {
            let e = format!("remove {}", marker.display());
            let at = log.iter().position(|l| *l == e).unwrap_or(usize::MAX);
            assert!(at < spawn, "{e} before the spawn: {log:?}");
        }
    }
}

#[test]
fn a_start_rewrites_the_config_and_deletes_the_session_files_before_the_spawn() {
    let (_sb, fake, server) = server();
    let home = server.home().clone();
    fake.files.lock().unwrap().insert(
        normalize_path(&home.config_path().to_string_lossy()),
        "[session]\nresume_agents_on_restore = true\n".into(),
    );
    for p in home.session_paths() {
        fake.files
            .lock()
            .unwrap()
            .insert(normalize_path(&p.to_string_lossy()), "{}".into());
    }
    assert_eq!(
        server.ensure().map(Ensured::into_started).map(|s| s.pid),
        Ok(PID)
    );
    assert_eq!(
        fake.file(&home.config_path()).as_deref(),
        Some(server_config(home.shell()).as_str())
    );
    for p in home.session_paths() {
        assert_eq!(fake.file(&p), None, "{}", p.display());
    }
    let log = fake.log();
    let spawn = log.iter().position(|e| e == "spawn").unwrap();
    let mut before: Vec<String> = vec![format!("write {}", home.config_path().display())];
    before.extend(
        home.session_paths()
            .iter()
            .map(|p| format!("remove {}", p.display())),
    );
    for e in &before {
        let at = log.iter().position(|l| l == e).unwrap_or(usize::MAX);
        assert!(at < spawn, "{e} before the spawn: {log:?}");
    }
    // The server runs with its home's env and is checked on its own socket.
    assert_eq!(
        *fake.spawned_args.lock().unwrap(),
        vec!["server".to_string()]
    );
    let env = fake.spawned_env.lock().unwrap().clone();
    let get = |k: &str| env.iter().find(|(n, _)| n == k).map(|(_, v)| v.clone());
    assert_eq!(get("KEITORA_HOME"), None);
    assert_eq!(
        get("HERDR_SOCKET_PATH").map(PathBuf::from),
        Some(home.sockets().api.clone())
    );
    assert_eq!(fake.calls(), vec![vec!["status", "server", "--json"]]);
}

#[test]
fn a_kill_on_close_start_never_adopts_anything_answering_its_pipes() {
    for (which, probe) in [
        (0, EndpointProbe::Present),
        (1, EndpointProbe::Present),
        (0, EndpointProbe::Other(5)),
    ] {
        let (_sb, fake, server) = server();
        let name = server.home().sockets().pipes()[which].clone();
        fake.probes.lock().unwrap().insert(name, probe);
        assert_eq!(
            server.ensure().map(Ensured::into_started),
            Err(ServerError::AlreadyRunning)
        );
        assert!(fake.log().is_empty(), "nothing written, spawned or run");
        assert!(fake.calls().is_empty());
    }
}

#[test]
fn a_start_refuses_a_second_start_while_running() {
    let (_sb, fake, server) = server();
    assert_eq!(
        server.ensure().map(Ensured::into_started).map(|s| s.pid),
        Ok(PID)
    );
    fake.log.lock().unwrap().clear();
    assert_eq!(
        server.ensure().map(Ensured::into_started),
        Err(ServerError::AlreadyRunning)
    );
    assert!(fake.log().is_empty());
}

#[test]
fn a_start_that_hands_off_or_answers_for_another_socket_is_torn_down() {
    let other = |fake: &Fake| {
        *fake.status.lock().unwrap() = Some(
            serde_json::json!({"running": true, "socket": fake.api,
                "capabilities": {"detached_server_daemon": true}})
            .to_string(),
        )
    };
    let elsewhere = |fake: &Fake| {
        *fake.status.lock().unwrap() = Some(
            serde_json::json!({"running": true, "socket": r"C:\elsewhere.sock",
                "capabilities": {"detached_server_daemon": false}})
            .to_string(),
        )
    };
    let foreign_marker = |fake: &Fake| *fake.marker_pid.lock().unwrap() = Some(7);
    for setup in [&other as &dyn Fn(&Fake), &elsewhere, &foreign_marker] {
        let (sb, fake, server) = server();
        setup(&fake);
        assert!(matches!(
            server.ensure().map(Ensured::into_started),
            Err(ServerError::NotOurs(_))
        ));
        assert!(fake.log().contains(&"terminate_job".to_string()));
        // Nothing was kept: every later call is refused as down, and runs nothing.
        fake.calls.lock().unwrap().clear();
        assert!(matches!(
            server.create(&sb.root.join("repos"), &pane_env(), None),
            Err(ServerError::Down(_))
        ));
        assert!(fake.calls().is_empty());
    }
}

// ---- ownership ----------------------------------------------------------------

/// Every way the server answering the pipe stops being this one.
type Breaker = Box<dyn Fn(&Fake)>;

fn not_ours_cases() -> Vec<(&'static str, Breaker)> {
    vec![
        (
            "a foreign pid serves the pipe",
            Box::new(|f: &Fake| *f.pipe_pid.lock().unwrap() = Some(999)),
        ),
        (
            "nothing serves the pipe",
            Box::new(|f: &Fake| *f.pipe_pid.lock().unwrap() = None),
        ),
        (
            "the server left its Job",
            Box::new(|f: &Fake| f.state.lock().unwrap().in_job = false),
        ),
        (
            "the server runs another image",
            Box::new(|f: &Fake| {
                *f.image.lock().unwrap() = r"C:\Users\x\.herdr\bin\herdr.exe".into()
            }),
        ),
        (
            "the server exited and another took the pipe",
            Box::new(|f: &Fake| {
                f.state.lock().unwrap().exited = Some(0);
                *f.pipe_pid.lock().unwrap() = Some(999);
            }),
        ),
    ]
}

#[test]
fn every_call_is_refused_with_no_herdr_call_when_the_server_is_not_ours() {
    for (why, break_it) in not_ours_cases() {
        let (sb, fake, server, pane) = started_with_pane();
        break_it(&fake);
        let results = [
            (
                "create",
                server
                    .create(&sb.root.join("repos"), &pane_env(), None)
                    .map(|_| ()),
            ),
            ("run_agent", server.run_agent(&pane, &agent(&sb), &[])),
            ("send_text", server.send_text(&pane, "hi")),
            ("send_keys", server.send_keys(&pane, "Enter")),
            ("read", server.read(&pane, 5).map(|_| ())),
            ("process_info", server.process_info(&pane).map(|_| ())),
            ("close", server.close(&pane)),
            ("list", server.list().map(|_| ())),
            ("status", server.status().map(|_| ())),
        ];
        for (what, r) in results {
            assert!(
                matches!(r, Err(ServerError::NotOurs(_) | ServerError::Down(_))),
                "{why}: {what} gave {r:?}"
            );
        }
        assert!(fake.calls().is_empty(), "{why}: {:?}", fake.calls());
        // The pane is still recorded: nothing was closed.
        assert!(server.owned().owns_pane(&pane));
    }
}

#[test]
fn a_stop_of_a_server_that_is_not_ours_sends_nothing_but_ends_its_own_job() {
    for (why, break_it) in not_ours_cases().into_iter().take(4) {
        let (_sb, fake, server, _pane) = started_with_pane();
        break_it(&fake);
        assert!(
            matches!(server.stop(), Err(ServerError::NotOurs(_))),
            "{why}"
        );
        assert!(fake.calls().is_empty(), "{why}: no `server stop`");
        assert_eq!(fake.log(), vec!["terminate_job".to_string()], "{why}");
    }
}

#[test]
fn a_started_server_is_logged_with_its_pid_home_and_pipe() {
    let sb = test_home();
    let home = home_at(&sb.root).unwrap();
    let started = Started {
        pid: PID,
        start_time: 1,
        version: Some("0.9.5".into()),
        inputs_changed: false,
    };
    let line = started_log_line(&started, &home);
    assert!(line.contains(&format!("pid {PID}")), "{line}");
    assert!(line.contains("version 0.9.5"), "{line}");
    assert!(
        line.contains(&format!("home {}", home.home().display())),
        "{line}"
    );
    let pipe = crate::server::isolation::pipe_name(&home.sockets().api);
    assert!(line.ends_with(&format!("pipe {pipe}")), "{line}");
}

// ---- calls --------------------------------------------------------------------

#[test]
fn create_sends_the_cwd_and_the_pane_variables() {
    let (sb, fake, server) = server();
    server.ensure().map(Ensured::into_started).unwrap();
    fake.calls.lock().unwrap().clear();
    let cwd = sb.root.join("repos").join("proj");
    let pane = server.create(&cwd, &pane_env(), None).unwrap();
    assert_eq!(pane.pane_id, "p1");
    assert_eq!(pane.terminal_id, "t1");
    assert!(server.owned().owns_pane("p1"));
    assert_eq!(
        fake.calls(),
        vec![vec![
            "workspace".to_string(),
            "create".into(),
            "--cwd".into(),
            cwd.display().to_string(),
            "--env".into(),
            "KEITORA_PANE=1".into(),
            "--env".into(),
            r"KEITORA_BIN=C:\Users\x\bin\keitora.exe".into(),
        ]]
    );
}

#[test]
fn create_refuses_a_bad_env_or_a_cwd_outside_the_lanes() {
    let (sb, fake, server) = server();
    server.ensure().map(Ensured::into_started).unwrap();
    fake.calls.lock().unwrap().clear();
    let cwd = sb.root.join("repos");
    let with = |k: &str, v: OsString| {
        let mut env = pane_env();
        env.push((k.into(), v));
        env
    };
    let replaced = |k: &str, v: OsString| {
        let mut env = pane_env();
        env.retain(|(n, _)| n != k);
        env.push((k.into(), v));
        env
    };
    let bin: OsString = sb.root.join("bin").into();
    let mut missing = pane_env();
    missing.retain(|(k, _)| k != "KEITORA_PANE");
    let bad = vec![
        ("HERDR_BIN_PATH", with("HERDR_BIN_PATH", bin.clone())),
        ("herdr_socket_path", with("herdr_socket_path", bin.clone())),
        ("HERDR_ENV", with("HERDR_ENV", "x".into())),
        ("XDG_CONFIG_HOME", with("XDG_CONFIG_HOME", bin.clone())),
        ("carrier", with("KEITORA_PANE_XDG_CONFIG_HOME", bin.clone())),
        ("perf", with("KEITORA_PERF_TRACE", "1".into())),
        ("other", with("FOO", "1".into())),
        ("path", with("PATH", bin.clone())),
        ("twice", with("KEITORA_PANE", "1".into())),
        ("bad name", with("A=B", "1".into())),
        ("missing", missing),
        (
            "live home",
            with("KEITORA_HOME", r"C:\Users\x\.keitora".into()),
        ),
        (
            "another bin",
            replaced("KEITORA_BIN", r"C:\Users\x\other\keitora.exe".into()),
        ),
    ];
    for (why, env) in bad {
        assert!(is_refused(server.create(&cwd, &env, None)), "{why}");
    }
    for cwd in [
        PathBuf::from(r"C:\Users\x\src\proj"),
        PathBuf::from(r"repos\proj"),
        sb.dir.path().join("other"),
    ] {
        assert!(
            is_refused(server.create(&cwd, &pane_env(), None)),
            "{}",
            cwd.display()
        );
    }
    assert!(fake.calls().is_empty());
}

#[test]
fn an_agent_prompt_goes_on_stdin_to_this_servers_pane_only() {
    let (_sb, fake, server, pane) = started_with_pane();
    server.agent_prompt(&pane, "first\nsecond").unwrap();
    assert_eq!(
        fake.calls(),
        vec![[
            "agent",
            "prompt",
            &pane,
            "--stdin",
            "--require-idle",
            "--multiline-needs-bracketed-paste"
        ]
        .map(String::from)
        .to_vec()]
    );
    assert_eq!(
        *fake.inputs.lock().unwrap(),
        vec![b"first\nsecond".to_vec()]
    );
    let log = fake.log.lock().unwrap().join("\n");
    assert!(log.contains("<12 bytes>"), "{log}");
    assert!(!log.contains("first"), "the text never in a label: {log}");
    fake.calls.lock().unwrap().clear();
    assert!(is_refused(server.agent_prompt("p99", "x")));
    assert!(is_refused(server.agent_prompt(&pane, "a\x1b[201~")));
    assert!(is_refused(server.agent_prompt(&pane, "  ")));
    let over = "x".repeat(keitora_term::stream::herdr_paste::PASTE_TEXT_MAX + 1);
    assert!(is_refused(server.agent_prompt(&pane, &over)));
    assert!(fake.calls().is_empty());
}

#[test]
fn a_paste_chunk_goes_to_this_servers_pane_only() {
    let (_sb, fake, server, pane) = started_with_pane();
    let chunk = format!(
        "{}a\nb{}",
        keitora_term::paste::BRACKET_START,
        keitora_term::paste::BRACKET_END
    );
    server.paste_chunk(&pane, &chunk).unwrap();
    assert_eq!(
        fake.calls(),
        vec![vec![
            "pane".to_string(),
            "send-text".into(),
            pane.clone(),
            chunk.clone()
        ]]
    );
    fake.calls.lock().unwrap().clear();
    assert!(is_refused(server.paste_chunk("p99", &chunk)));
    assert!(is_refused(server.paste_chunk(&pane, "a\x1bb")));
    assert!(is_refused(server.paste_chunk(&pane, "-a")));
    assert!(fake.calls().is_empty());
}

#[test]
fn send_text_and_keys_type_into_this_servers_pane_only() {
    let (_sb, fake, server, pane) = started_with_pane();
    server.send_text(&pane, "the handoff").unwrap();
    server.send_keys(&pane, "Enter").unwrap();
    assert_eq!(
        fake.calls(),
        vec![
            vec![
                "pane".to_string(),
                "send-text".into(),
                pane.clone(),
                "the handoff".into()
            ],
            vec![
                "pane".to_string(),
                "send-keys".into(),
                pane.clone(),
                "Enter".into()
            ],
        ]
    );
    fake.calls.lock().unwrap().clear();
    assert!(is_refused(server.send_text("p99", "x")));
    assert!(is_refused(server.send_keys("p99", "Enter")));
    assert!(is_refused(server.send_text(&pane, "a\nb")));
    assert!(is_refused(server.send_text(&pane, "-x")));
    assert!(is_refused(
        server.send_text(&pane, &"x".repeat(SEND_TEXT_MAX + 1))
    ));
    assert!(is_refused(server.send_keys(&pane, "Tab")));
    assert!(fake.calls().is_empty());
}

#[test]
fn read_gives_the_panes_recent_text_and_refuses_a_bad_count() {
    let (_sb, fake, server, pane) = started_with_pane();
    assert_eq!(server.read(&pane, 40).unwrap(), "line one\nline two\n");
    assert_eq!(
        fake.calls(),
        vec![
            ["pane", "read", &pane, "--source", "recent", "--format", "text", "--lines", "40"]
                .map(String::from)
                .to_vec()
        ]
    );
    fake.calls.lock().unwrap().clear();
    assert!(is_refused(server.read(&pane, 0)));
    assert!(is_refused(server.read(&pane, READ_LINES_MAX + 1)));
    assert!(is_refused(server.read("p99", 5)));
    assert!(fake.calls().is_empty());
}

#[test]
fn process_info_reads_the_shell_and_foreground_pids_and_their_images() {
    let (_sb, fake, server, pane) = started_with_pane();
    assert_eq!(
        server.process_info(&pane).unwrap(),
        PaneProcessInfo {
            shell_pid: Some(10),
            pids: vec![11, 12]
        }
    );
    assert_eq!(
        fake.calls(),
        vec![["pane", "process-info", "--pane", &pane]
            .map(String::from)
            .to_vec()]
    );
    fake.images
        .lock()
        .unwrap()
        .insert(11, r"C:\tools\codex.exe".into());
    fake.images.lock().unwrap().insert(12, String::new());
    assert_eq!(
        server.process_image(11).as_deref(),
        Some(r"C:\tools\codex.exe")
    );
    assert_eq!(server.process_image(12), None, "a process that isn't alive");
    fake.calls.lock().unwrap().clear();
    assert!(is_refused(server.process_info("p99")));
    assert!(fake.calls().is_empty());
}

#[test]
fn process_info_without_its_object_is_an_error_and_an_empty_list_is_empty() {
    let (_sb, fake, server, pane) = started_with_pane();
    *fake.process_info.lock().unwrap() = r#"{"result":{}}"#.into();
    assert!(matches!(
        server.process_info(&pane),
        Err(ServerError::Herdr(HerdrError::Parse(_)))
    ));
    *fake.process_info.lock().unwrap() =
        r#"{"result":{"process_info":{"shell_pid":10,"foreground_processes":[]}}}"#.into();
    assert_eq!(
        server.process_info(&pane).unwrap(),
        PaneProcessInfo {
            shell_pid: Some(10),
            pids: vec![]
        }
    );
    *fake.process_info.lock().unwrap() = r#"{"result":{"process_info":{}}}"#.into();
    assert_eq!(
        server.process_info(&pane).unwrap(),
        PaneProcessInfo::default()
    );
}

#[test]
fn each_labeled_call_is_counted_as_one_herdr_spawn() {
    use keitora_probe_counters::{Counter, Registry};
    let (_sb, _fake, server, _pane) = started_with_pane();
    let reg = Registry::new();
    let q = Duration::from_secs(5);
    for _ in 0..3 {
        server
            .call_labeled_probed(&reg, &["pane", "list"], "pane list", q)
            .unwrap();
    }
    assert_eq!(reg.counter(Counter::HerdrSpawn), 3);
    // A call refused by the ownership check never runs, so it is not counted.
    server.stop().unwrap();
    let before = reg.counter(Counter::HerdrSpawn);
    assert!(server
        .call_labeled_probed(&reg, &["pane", "list"], "pane list", q)
        .is_err());
    assert_eq!(reg.counter(Counter::HerdrSpawn), before);
}

#[test]
fn close_and_list_reach_only_this_servers_panes() {
    let (sb, fake, server, pane) = started_with_pane();
    // A pane some other client made on the server is never listed or closed.
    fake.panes
        .lock()
        .unwrap()
        .push(("foreign".into(), "tf".into()));
    let listed: Vec<String> = server
        .list()
        .unwrap()
        .into_iter()
        .map(|p| p.pane_id)
        .collect();
    assert_eq!(listed, vec![pane.clone()]);
    fake.calls.lock().unwrap().clear();
    assert!(is_refused(server.close("foreign")));
    assert!(fake.calls().is_empty());
    server.close(&pane).unwrap();
    assert_eq!(
        fake.calls(),
        vec![vec!["pane".to_string(), "close".into(), pane.clone()]]
    );
    assert!(!server.owned().owns_pane(&pane));
    // Closed once: a second close is refused (the id may be handed out again).
    assert!(is_refused(server.close(&pane)));
    let _ = sb;
}

#[test]
fn status_reads_our_server() {
    let (_sb, _fake, server, _pane) = started_with_pane();
    let s = server.status().unwrap();
    assert!(s.running);
    assert_eq!(s.version.as_deref(), Some("0.9.5"));
}

// ---- stop ---------------------------------------------------------------------

#[test]
fn stop_asks_the_server_then_ends_the_job_and_forgets_the_panes() {
    let (sb, fake, server, pane) = started_with_pane();
    server.stop().unwrap();
    assert_eq!(
        fake.log(),
        vec!["run server stop".to_string(), "terminate_job".into()]
    );
    assert!(!server.owned().owns_pane(&pane));
    // Stopped: nothing to stop, every call is down, and a new start works.
    fake.log.lock().unwrap().clear();
    assert_eq!(server.stop(), Ok(()));
    assert!(fake.log().is_empty());
    assert!(matches!(server.list(), Err(ServerError::Down(_))));
    assert_eq!(
        server.ensure().map(Ensured::into_started).map(|s| s.pid),
        Ok(PID)
    );
    assert!(server
        .create(&sb.root.join("repos"), &pane_env(), None)
        .is_ok());
}

#[test]
fn stop_of_a_server_that_already_exited_just_ends_the_job() {
    let (_sb, fake, server, _pane) = started_with_pane();
    fake.state.lock().unwrap().exited = Some(3);
    assert_eq!(server.stop(), Ok(()));
    assert!(fake.calls().is_empty());
    assert_eq!(fake.log(), vec!["terminate_job".to_string()]);
}

// ---- attaching ------------------------------------------------------------------

#[test]
fn the_stream_port_opens_only_this_servers_terminals() {
    use keitora_term::stream::{LinkError, PaneId, Size};
    let (_sb, _fake, server, _pane) = started_with_pane();
    let port = server.stream_port();
    let foreign = port.open(&PaneId("t9".into()), Size::new(80, 24), 0);
    assert!(matches!(foreign, Err(LinkError::NotFound)));
    // A stop forgets this server's terminals too.
    server.stop().unwrap();
    let gone = port.open(&PaneId("t1".into()), Size::new(80, 24), 0);
    assert!(matches!(gone, Err(LinkError::NotFound)));
}

#[test]
fn the_exit_signal_needs_a_running_server_and_reports_its_exit() {
    let (_sb, fake, server) = server();
    assert!(matches!(server.exit_signal(), Err(ServerError::Down(_))));
    assert_eq!(
        server.ensure().map(Ensured::into_started).map(|s| s.pid),
        Ok(PID)
    );
    let exited = server.exit_signal().unwrap();
    assert!(exited.try_recv().is_err(), "nothing while it runs");
    // The process exits with a code: the signal reports it.
    fake.state.lock().unwrap().exited = Some(3);
    assert_eq!(futures::executor::block_on(exited.recv()), Ok(Some(3)));
}

// ---- the lock -------------------------------------------------------------------

/// A server shared with its fake's probe, which records whether the server's lock was
/// free at each CLI call and wait.
type Seen = Arc<Mutex<Vec<(String, bool)>>>;

fn probed() -> (Sb, Arc<Fake>, Arc<Server>, Seen) {
    let sb = test_home();
    let home = home_at(&sb.root).unwrap();
    let fake = Fake::new(&home);
    let server = Arc::new(Server::new(home, fake.clone()));
    let seen: Seen = Arc::default();
    let (weak, rec) = (Arc::downgrade(&server), seen.clone());
    *fake.probe.lock().unwrap() = Some(Box::new(move |what: &str| {
        let s: Option<Arc<Server>> = Weak::upgrade(&weak);
        let free = s.is_some_and(|s| s.running.try_lock().is_ok());
        rec.lock().unwrap().push((what.to_string(), free));
    }));
    (sb, fake, server, seen)
}

#[test]
fn the_lock_is_free_during_every_cli_call_and_every_wait() {
    let (sb, fake, server, seen) = probed();
    fake.late_markers.store(true, Ordering::SeqCst);
    assert_eq!(
        server.ensure().map(Ensured::into_started).map(|s| s.pid),
        Ok(PID)
    );
    let pane = server
        .create(&sb.root.join("repos"), &pane_env(), None)
        .unwrap();
    server.list().unwrap();
    server.close(&pane.pane_id).unwrap();
    server.stop().unwrap();
    let seen = seen.lock().unwrap().clone();
    assert!(seen.iter().any(|(w, _)| w == "sleep"), "{seen:?}");
    // status (start), create, list, close, server stop.
    assert_eq!(
        seen.iter().filter(|(w, _)| w == "run").count(),
        5,
        "{seen:?}"
    );
    assert!(seen.iter().all(|(_, free)| *free), "{seen:?}");
}

#[test]
fn a_start_gives_what_it_learned() {
    let (_sb, _fake, server) = server();
    assert_eq!(
        server.ensure().map(Ensured::into_started),
        Ok(Started {
            pid: PID,
            start_time: u64::from(PID),
            version: Some("0.9.5".into()),
            inputs_changed: false,
        })
    );
}

#[test]
fn a_stop_records_that_the_pid_is_gone_and_the_job_empty() {
    let (_sb, _fake, server, _pane) = started_with_pane();
    assert_eq!(server.last_stop(), None);
    server.stop().unwrap();
    assert_eq!(
        server.last_stop(),
        Some(Stopped {
            pid: PID,
            job_empty: true,
            process_gone: true,
        })
    );
}

#[test]
fn a_stop_during_a_start_cancels_it_without_waiting() {
    let (_sb, fake, server, _seen) = probed();
    fake.late_markers.store(true, Ordering::SeqCst);
    let (weak, stops) = (Arc::downgrade(&server), Arc::new(Mutex::new(Vec::new())));
    let rec = stops.clone();
    *fake.probe.lock().unwrap() = Some(Box::new(move |what: &str| {
        if what == "sleep" {
            if let Some(s) = Weak::upgrade(&weak) {
                rec.lock().unwrap().push(s.stop());
            }
        }
    }));
    assert!(matches!(
        server.ensure().map(Ensured::into_started),
        Err(ServerError::Down(_))
    ));
    assert_eq!(*stops.lock().unwrap(), vec![Ok(())]);
    assert!(fake.log().contains(&"terminate_job".to_string()));
    // Nothing was kept, and the next start runs.
    *fake.probe.lock().unwrap() = None;
    assert!(matches!(server.list(), Err(ServerError::Down(_))));
    assert_eq!(
        server.ensure().map(Ensured::into_started).map(|s| s.pid),
        Ok(PID)
    );
}

#[test]
fn create_refuses_a_cwd_with_a_relative_part() {
    let (sb, fake, server) = server();
    server.ensure().map(Ensured::into_started).unwrap();
    fake.calls.lock().unwrap().clear();
    for cwd in [
        sb.root.join("repos").join("..").join("repos"),
        sb.root.join(".").join("repos"),
        sb.root
            .join("repos")
            .join("..")
            .join("..")
            .join("elsewhere"),
    ] {
        assert!(
            is_refused(server.create(&cwd, &pane_env(), None)),
            "{}",
            cwd.display()
        );
    }
    assert!(fake.calls().is_empty());
}

// ---- the lanes and the live gate -----------------------------------------------------

use crate::server::live_fakes::{pane, FakeLive, LANE};

/// The live machine as the gate reads it: healthy, with one pane elsewhere.
fn quiet_live() -> FakeLive {
    FakeLive::with_panes(vec![pane("p1", Some(r"D:\repos\other-proj"))])
}

/// A gate over [`quiet_live`].
fn quiet_gate() -> Result<LiveGate, String> {
    Ok(LiveGate::new(Arc::new(quiet_live())))
}

fn live_vars() -> Vec<(OsString, OsString)> {
    let mut v = vars();
    v.extend(os(&[
        ("KEITORA_DATA_DIR", r"D:\scratch\data"),
        ("KEITORA_PANE", "1"),
        ("GIT_DIR", r"D:\repos\proj\.git"),
        ("HERDR_PANE_ID", "w1:p1"),
    ]));
    v
}

fn live_spec<'a>(
    data: &'a Path,
    allowed: Vec<PathBuf>,
    vars: &'a [(OsString, OsString)],
) -> LiveShellSpec<'a> {
    LiveShellSpec {
        rules: &WindowsRules,
        server: settings_in(data),
        data_dir: data,
        allowed,
        live: &[],
        vars,
        pane_vars: real_pane_vars(),
        app_dir: None,
        update_home: None,
        cli_dir: None,
        login_path: None,
    }
}

/// A pane's variables.
fn real_pane_vars() -> Vec<(String, OsString)> {
    vec![
        ("KEITORA_PANE".into(), "1".into()),
        ("KEITORA_BIN".into(), r"C:\Users\x\bin\keitora.exe".into()),
    ]
}

/// A home in `data` with the lane [`LANE`], the user's XDG config dir set to `D:\cfg`.
fn real_home_in(data: &Path) -> Result<ServerHome, ServerError> {
    let mut vars = live_vars();
    vars.retain(|(k, _)| k != "XDG_CONFIG_HOME" && k != "XDG_STATE_HOME");
    vars.extend(os(&[("XDG_CONFIG_HOME", r"D:\cfg")]));
    ServerHome::live_shell(
        quiet_gate,
        live_spec(data, vec![PathBuf::from(LANE)], &vars),
    )
}

#[test]
fn a_home_hands_panes_the_user_s_env_and_takes_only_its_own_variables() {
    let dir = tempfile::tempdir().unwrap();
    let home = real_home_in(&dir.path().join("data")).unwrap();
    let set = &home.env().set;
    let get = |k: &str| {
        set.iter()
            .find(|(n, _)| n.eq_ignore_ascii_case(k))
            .map(|(_, v)| v.to_string_lossy().into_owned())
    };
    // No Keitora home of its own on the server, and the user's own XDG dirs for the panes.
    assert_eq!(get("KEITORA_HOME"), None);
    assert_eq!(get("KEITORA_PROJECT"), None);
    assert_eq!(
        get("KEITORA_PANE_XDG_CONFIG_HOME").as_deref(),
        Some(r"D:\cfg")
    );
    assert_eq!(get("KEITORA_PANE_XDG_STATE_HOME").as_deref(), Some(""));
    // A pane carries exactly the home's variables: no PATH, nothing else, no other value.
    assert!(check_pane_env(&home, &real_pane_vars()).is_ok());
    let mut with_path = real_pane_vars();
    with_path.push(("PATH".into(), r"C:\x".into()));
    let mut other = real_pane_vars();
    other[1].1 = r"C:\y\keitora.exe".into();
    let mut twice = real_pane_vars();
    twice.push(("keitora_pane".into(), "1".into()));
    let mut herdr = real_pane_vars();
    herdr.push(("HERDR_BIN_PATH".into(), r"C:\x".into()));
    let mut xdg = real_pane_vars();
    xdg.push(("XDG_CONFIG_HOME".into(), r"C:\x".into()));
    for (what, env) in [
        ("PATH", with_path),
        ("another value", other),
        ("a missing marker", real_pane_vars()[1..].to_vec()),
        ("twice", twice),
        ("a herdr variable", herdr),
        ("an XDG dir", xdg),
        ("none", Vec::new()),
    ] {
        assert!(is_refused(check_pane_env(&home, &env)), "{what}");
    }
}

#[test]
fn a_home_refuses_pane_variables_it_doesnt_know_or_without_the_marker() {
    let dir = tempfile::tempdir().unwrap();
    let vars = live_vars();
    for bad in [
        vec![
            ("KEITORA_PANE".to_string(), OsString::from("1")),
            ("GIT_DIR".into(), "x".into()),
        ],
        vec![("KEITORA_BIN".to_string(), OsString::from(r"C:\x"))],
        vec![("KEITORA_PANE".to_string(), OsString::new())],
    ] {
        let r = ServerHome::live_shell(
            quiet_gate,
            LiveShellSpec {
                rules: &WindowsRules,
                pane_vars: bad.clone(),
                ..live_spec(&dir.path().join("data"), vec![PathBuf::from(LANE)], &vars)
            },
        );
        assert!(is_refused(r), "{bad:?}");
    }
}

type LiveRig = (tempfile::TempDir, Arc<Fake>, Server, Arc<FakeLive>);

/// A started server on the live gate over `live`, its fake server's calls cleared.
fn live_server(live: FakeLive) -> LiveRig {
    let dir = tempfile::tempdir().unwrap();
    let gate = Arc::new(live);
    let vars = live_vars();
    let home = ServerHome::live_shell(
        || Ok(LiveGate::new(gate.clone())),
        live_spec(&dir.path().join("data"), vec![PathBuf::from(LANE)], &vars),
    )
    .unwrap();
    let fake = Fake::new(&home);
    let server = Server::new(home, fake.clone());
    assert_eq!(
        server.ensure().map(Ensured::into_started).map(|s| s.pid),
        Ok(PID)
    );
    fake.calls.lock().unwrap().clear();
    (dir, fake, server, gate)
}

fn creates(fake: &Fake) -> usize {
    fake.calls()
        .iter()
        .filter(|c| c.first().map(String::as_str) == Some("workspace"))
        .count()
}

/// The server inherits the app's env (the user's own `PATH`, profile and system variables,
/// which its panes need) less the variables it scrubs.
#[test]
fn the_server_inherits_the_app_env_less_its_scrubbed_variables() {
    let dir = tempfile::tempdir().unwrap();
    let home = real_home_in(&dir.path().join("data")).unwrap();
    let cmd = home.server_command().unwrap();
    assert_eq!(
        cmd.get_args().collect::<Vec<_>>(),
        vec![OsStr::new("server")]
    );
    let envs: Vec<(String, Option<OsString>)> = cmd
        .get_envs()
        .map(|(k, v)| (k.to_string_lossy().into_owned(), v.map(OsStr::to_os_string)))
        .collect();
    for k in [
        "KEITORA_DATA_DIR",
        "HERDR_PANE_ID",
        "GIT_DIR",
        "KEITORA_PANE",
    ] {
        assert!(
            envs.iter()
                .any(|(n, v)| n.eq_ignore_ascii_case(k) && v.is_none()),
            "{k} is not removed from an inherited env: {envs:?}"
        );
    }
    // What it sets, it sets for itself: its herdr paths and XDG dirs, the panes' carriers.
    for (k, v) in &envs {
        if v.is_some() {
            assert!(
                k.starts_with("HERDR_")
                    || k.starts_with("XDG_")
                    || k.starts_with("KEITORA_PANE_XDG_"),
                "{k} is set on the server"
            );
        }
    }
}

/// The fork's pane-env carrier is no home's yet: the panes keep the fork's stock env.
#[test]
fn pane_env_stock_leaves_the_carrier_unset() {
    let dir = tempfile::tempdir().unwrap();
    let home = real_home_in(&dir.path().join("data")).unwrap();
    let (carrier, _) = PANE_ENV_CARRIER.expect("the fork's carrier");
    let cmd = home.server_command().unwrap();
    assert!(!cmd
        .get_envs()
        .any(|(k, v)| v.is_some() && k.eq_ignore_ascii_case(carrier)));
}

/// With the panes on the process's own environment, the carrier is set on the server, and
/// one the starting process had (any value) is dropped by the scrub first.
#[test]
fn pane_env_carrier_is_set_after_the_scrub() {
    let sb = test_home();
    let data = sb.data();
    let (carrier, value) = PANE_ENV_CARRIER.expect("the fork's carrier");
    let mut v = vars();
    v.extend(os(&[(carrier, "stock")]));
    let home = ServerHome::live_shell(
        quiet_gate,
        LiveShellSpec {
            rules: &WindowsRules,
            server: ServerSettings {
                pane_env: PaneEnv::Process,
                ..settings_in(&data)
            },
            ..home_spec(&sb.root, &data, &v)
        },
    )
    .unwrap();
    let set: Vec<(String, Option<String>)> = home
        .server_command()
        .unwrap()
        .get_envs()
        .filter(|(k, _)| k.eq_ignore_ascii_case(carrier))
        .map(|(k, v)| {
            (
                k.to_string_lossy().into_owned(),
                v.map(|v| v.to_string_lossy().into_owned()),
            )
        })
        .collect();
    assert_eq!(set, [(carrier.to_string(), Some(value.to_string()))]);
}

#[test]
fn the_home_refuses_a_data_folder_in_a_live_home_and_a_bad_lane() {
    let in_live = PathBuf::from(r"C:\Users\x\.keitora\gpui");
    assert!(is_refused(real_home_in(&in_live)));
    let dir = tempfile::tempdir().unwrap();
    let vars = live_vars();
    let with = |lanes: Vec<PathBuf>| {
        ServerHome::live_shell(quiet_gate, live_spec(dir.path(), lanes, &vars))
    };
    for lane in [r"repos\main", r"D:\repos\proj-wt\..\main"] {
        assert!(is_refused(with(vec![PathBuf::from(lane)])), "{lane}");
    }
    assert!(is_refused(with(Vec::new())));
}

/// A lane opens while the old herdr is provably down, with no call to it; a running one
/// with a pane in the worktree refuses.
#[test]
fn a_lane_opens_with_no_call_while_the_old_herdr_is_down() {
    let down = FakeLive::stopped;
    let (_dir, fake, server, live) = live_server(down());
    let env = real_pane_vars();
    server.create(Path::new(LANE), &env, None).unwrap();
    assert_eq!(creates(&fake), 1);
    assert_eq!(live.calls(), 0, "no call to a herdr that's down");
    let facts = server.last_exclusive().unwrap();
    assert_eq!((facts.server, facts.pane_count), (None, 0));
    let there = FakeLive::with_panes(vec![pane("p1", Some(LANE))]);
    let (_dir, fake, server, _) = live_server(there);
    assert!(is_refused(server.create(Path::new(LANE), &env, None)));
    assert_eq!(creates(&fake), 0);
}

/// A lane with a live pane in or above its worktree is refused with the gate's own text and
/// runs nothing: no workspace create, and no gate facts kept. A clear lane opens, and runs
/// no agent its pane wasn't made for.
#[test]
fn a_lane_under_a_live_pane_is_refused_with_the_gate_s_text_and_runs_nothing() {
    for cwd in [
        LANE.to_string(),
        format!(r"{LANE}\src"),
        r"D:\repos\proj-wt".to_string(),
    ] {
        let live = FakeLive::with_panes(vec![pane("p1", Some(&cwd))]);
        let (_dir, fake, server, _) = live_server(live);
        let r = server.create(Path::new(LANE), &real_pane_vars(), None);
        let Err(ServerError::Refused(m)) = r else {
            panic!("{cwd}: {r:?}");
        };
        assert_eq!(m, "the live herdr already has a pane there (p1)", "{cwd}");
        assert_eq!(creates(&fake), 0, "{cwd}");
        assert!(server.last_exclusive().is_none(), "{cwd}");
    }
    let (dir, fake, server, _) = live_server(quiet_live());
    let pane = server
        .create(Path::new(LANE), &real_pane_vars(), None)
        .unwrap();
    assert_eq!(creates(&fake), 1);
    assert_eq!(server.last_exclusive().map(|f| f.pane_count), Some(1));
    let claude = dir.path().join("claude.exe");
    std::fs::write(&claude, "").unwrap();
    let before = fake.calls().len();
    assert!(is_refused(server.run_agent(&pane.pane_id, &claude, &[])));
    assert_eq!(fake.calls().len(), before, "no agent typed");
}

#[test]
fn a_lane_opens_only_in_its_worktree_after_the_gate() {
    let (_dir, fake, server, gate) = live_server(quiet_live());
    let env = real_pane_vars();
    assert!(is_refused(server.create(
        Path::new(r"D:\repos\proj-wt\alpha"),
        &env,
        None
    )));
    assert_eq!(gate.calls(), 0, "no gate call for a wrong folder");
    server.create(Path::new(LANE), &env, None).unwrap();
    assert_eq!(creates(&fake), 1);
    assert_eq!(server.last_exclusive().map(|f| f.pane_count), Some(1));
}

#[test]
fn a_lane_is_refused_without_a_clear_gate_and_makes_no_create() {
    for gate in [
        FakeLive {
            autorun: Ok(vec!["HKCU".into()]),
            ..quiet_live()
        },
        FakeLive::with_panes(vec![pane("p1", Some(LANE))]),
    ] {
        let (_dir, fake, server, _gate) = live_server(gate);
        let env = real_pane_vars();
        assert!(is_refused(server.create(Path::new(LANE), &env, None)));
        assert_eq!(creates(&fake), 0);
    }
}

#[test]
fn the_server_is_built_only_through_a_good_home() {
    let dir = tempfile::tempdir().unwrap();
    let data = dir.path().join("data");
    let vars = live_vars();
    let fake = Fake::new(&real_home_in(&data).unwrap());
    let server = Server::live(
        quiet_gate,
        live_spec(&data, vec![PathBuf::from(LANE)], &vars),
        fake.clone(),
    )
    .unwrap();
    assert_eq!(server.home().scope().allowed, [PathBuf::from(LANE)]);
    let bad = Server::live(quiet_gate, live_spec(&data, Vec::new(), &vars), fake);
    assert!(is_refused(bad.map(|_| ())), "the home's refusals stand");
}

#[test]
fn the_live_gate_is_made_only_for_a_home_that_passes_its_own_checks() {
    let dir = tempfile::tempdir().unwrap();
    let data = dir.path().join("data");
    let vars = live_vars();
    let made = AtomicU32::new(0);
    let gate = || {
        made.fetch_add(1, Ordering::SeqCst);
        quiet_gate()
    };
    // No lane; and a data folder inside a live home the caller names (and only that).
    let live_home = [PathBuf::from(r"D:\live")];
    let refused_homes = [
        live_spec(&data, Vec::new(), &vars),
        LiveShellSpec {
            rules: &WindowsRules,
            live: &live_home,
            ..live_spec(Path::new(r"D:\live\data"), vec![PathBuf::from(LANE)], &vars)
        },
    ];
    for spec in refused_homes {
        assert!(is_refused(ServerHome::live_shell(gate, spec)));
    }
    assert_eq!(
        made.load(Ordering::SeqCst),
        0,
        "no refused home reads the live machine"
    );
    assert!(
        ServerHome::live_shell(gate, live_spec(&data, vec![PathBuf::from(LANE)], &vars),).is_ok()
    );
    assert_eq!(made.load(Ordering::SeqCst), 1);
    let failing = ServerHome::live_shell(
        || Err("no live herdr".to_string()),
        live_spec(&data, vec![PathBuf::from(LANE)], &vars),
    );
    assert!(
        is_refused(failing),
        "a gate that can't be made refuses the home"
    );
}

#[test]
fn flow_verbs_never_carry_the_parents_herdr_vars() {
    // Our shells run inside a live herdr pane and inherit its socket and config paths.
    let sb = test_home();
    let mut parent = vars();
    parent.extend(os(&[
        ("HERDR_SOCKET_PATH", r"\\.\pipe\live-bogus"),
        ("herdr_socket_path", r"\\.\pipe\live-bogus-lower"),
        ("HERDR_CONFIG_PATH", r"C:\live\bogus.toml"),
    ]));
    let home = home_with(&sb.root, &parent).unwrap();
    let resume = r#""C:\tools\claude.exe" --resume mock-thread-1 & exit"#;
    let calls: Vec<Vec<&str>> = vec![
        vec!["pane", "send-text", "p1", "hi"],
        vec!["pane", "send-keys", "p1", "Enter"],
        vec![
            "pane", "read", "p1", "--source", "recent", "--format", "text", "--lines", "20",
        ],
        vec!["pane", "process-info", "--pane", "p1"],
        vec!["pane", "run", "p1", resume],
    ];
    for call in calls {
        let args: Vec<String> = call.iter().map(|s| s.to_string()).collect();
        let cmd = home.command(&args).unwrap();
        let mut config_seen = false;
        for (k, v) in cmd.get_envs() {
            let k = k.to_string_lossy();
            let shown = v.map(|v| v.to_string_lossy().into_owned());
            if k.eq_ignore_ascii_case("HERDR_CONFIG_PATH") {
                config_seen = true;
                let v = shown.clone().expect("the config path is set");
                assert!(
                    v.starts_with(&home.home().to_string_lossy().into_owned()),
                    "{call:?}: {v}"
                );
            }
            if k.to_ascii_uppercase().starts_with("HERDR_") {
                // Only the home's own value, never anything inherited.
                if let Some(v) = shown {
                    assert!(!v.contains("bogus"), "{call:?}: {k}={v}");
                    assert!(
                        v.starts_with(&home.home().to_string_lossy().into_owned()),
                        "{call:?}: {k}={v}"
                    );
                }
            }
        }
        assert!(config_seen, "{call:?}");
    }
}

#[test]
fn a_start_spawns_the_server_with_exactly_its_env() {
    let (_sb, fake, server) = server();
    server.ensure().map(Ensured::into_started).unwrap();
    let mut spawned = fake.spawned_env.lock().unwrap().clone();
    spawned.sort();
    let mut want: Vec<(String, String)> = server
        .home()
        .server_env()
        .iter()
        .map(|(k, v)| (k.clone(), v.to_string_lossy().into_owned()))
        .collect();
    want.sort();
    assert_eq!(spawned, want);
}

mod live_agents;

// ---- ensure: kill-on-close and detached ---------------------------------------

/// A home whose server lives as `life`.
fn server_living(life: ServerLife) -> (Sb, Arc<Fake>, Server) {
    let sb = test_home();
    let data = sb.data();
    let v = vars();
    let home = ServerHome::live_shell(
        quiet_gate,
        LiveShellSpec {
            rules: &WindowsRules,
            server: ServerSettings {
                life,
                ..settings_in(&data)
            },
            ..home_spec(&sb.root, &data, &v)
        },
    )
    .unwrap();
    let fake = Fake::new(&home);
    let server = Server::new(home, fake.clone());
    (sb, fake, server)
}

/// A detached server of the bundled build already answering the home's pipes, its markers
/// written: what a start finds after the app that started it quit.
fn running_detached(fake: &Fake, server: &Server) {
    for name in server.home().sockets().pipes() {
        fake.probes
            .lock()
            .unwrap()
            .insert(name.to_string(), EndpointProbe::Present);
    }
    fake.write_markers();
    *fake.pipe_pid.lock().unwrap() = Some(PID);
}

#[test]
fn kill_on_close_start_assigns_the_job() {
    let (_sb, fake, server) = server_living(ServerLife::KillOnClose);
    let ensured = server.ensure().unwrap();
    assert!(
        matches!(ensured, Ensured::Started(ref s) if s.pid == PID),
        "{ensured:?}"
    );
    let log = fake.log();
    assert!(log.contains(&"spawn".to_string()), "{log:?}");
    assert!(!log.contains(&"spawn_detached".to_string()), "{log:?}");
    assert!(fake.state.lock().unwrap().in_job);
    // Its stop ends the Job.
    server.stop().unwrap();
    assert!(fake.log().contains(&"terminate_job".to_string()));
    assert_eq!(server.last_stop().map(|s| s.job_empty), Some(true));
}

#[test]
fn detached_start_uses_no_job() {
    let (_sb, fake, server) = server_living(ServerLife::Detached);
    let ensured = server.ensure().unwrap();
    assert!(
        matches!(ensured, Ensured::Started(ref s) if s.pid == PID),
        "{ensured:?}"
    );
    let log = fake.log();
    assert!(log.contains(&"spawn_detached".to_string()), "{log:?}");
    assert!(!log.contains(&"spawn".to_string()), "{log:?}");
    assert!(!fake.state.lock().unwrap().in_job);
    // Calls run behind the detached ownership check.
    assert!(server.status().is_ok());
    // Its stop asks the server to stop, then ends the process it still owns: no Job.
    server.stop().unwrap();
    let log = fake.log();
    assert!(log.iter().any(|l| l == "run server stop"), "{log:?}");
    assert!(
        log.iter().any(|l| l.starts_with(&format!("kill {PID} "))),
        "{log:?}"
    );
    assert!(!log.contains(&"terminate_job".to_string()), "{log:?}");
    assert_eq!(server.last_stop().map(|s| s.process_gone), Some(true));
}

/// What herdr reports for a server with no console outside a kill-on-close Job: what a
/// detached start makes (an app with no console of its own starts it so).
fn reports_a_detached_daemon(fake: &Fake) {
    *fake.status.lock().unwrap() = Some(
        serde_json::json!({"running": true, "version": "0.9.5", "socket": fake.api,
            "capabilities": {"detached_server_daemon": true}})
        .to_string(),
    );
}

#[test]
fn a_detached_start_or_adoption_accepts_a_server_herdr_calls_a_detached_daemon() {
    let (_sb, fake, server) = server_living(ServerLife::Detached);
    reports_a_detached_daemon(&fake);
    let ensured = server.ensure().unwrap();
    assert!(
        matches!(ensured, Ensured::Started(ref s) if s.pid == PID),
        "{ensured:?}"
    );
    assert!(server.status().is_ok());

    let (_sb, fake, server) = server_living(ServerLife::Detached);
    running_detached(&fake, &server);
    reports_a_detached_daemon(&fake);
    let ensured = server.ensure().unwrap();
    assert!(
        matches!(ensured, Ensured::Adopted(ref s) if s.pid == PID),
        "{ensured:?}"
    );
    // A kill-on-close start that says so still handed off: torn down.
    let (_sb, fake, server) = server_living(ServerLife::KillOnClose);
    reports_a_detached_daemon(&fake);
    assert!(matches!(server.ensure(), Err(ServerError::NotOurs(_))));
    assert!(fake.log().contains(&"terminate_job".to_string()));
}

#[test]
fn ensure_adopts_a_server_with_matching_image_and_marker() {
    let (_sb, fake, server) = server_living(ServerLife::Detached);
    running_detached(&fake, &server);
    let ensured = server.ensure().unwrap();
    assert!(
        matches!(ensured, Ensured::Adopted(ref s) if s.pid == PID),
        "{ensured:?}"
    );
    // Nothing was spawned, rewritten or deleted: the running server is left as it is.
    let log = fake.log();
    assert!(
        !log.iter()
            .any(|l| l.starts_with("spawn") || l.starts_with("write") || l.starts_with("remove")),
        "{log:?}"
    );
    // The adopted server is held: a second ensure is refused while it runs.
    assert_eq!(server.ensure(), Err(ServerError::AlreadyRunning));
}

#[test]
fn ensure_refuses_a_foreign_server() {
    // Another image on the pipe: a stock herdr, never adopted and never ended.
    let (_sb, fake, server) = server_living(ServerLife::Detached);
    running_detached(&fake, &server);
    *fake.image.lock().unwrap() = r"C:\Users\x\.herdr\bin\herdr.exe".into();
    assert!(matches!(server.ensure(), Err(ServerError::NotOurs(_))));
    // Markers naming another PID.
    let (_sb, fake, server) = server_living(ServerLife::Detached);
    running_detached(&fake, &server);
    *fake.marker_pid.lock().unwrap() = Some(PID + 1);
    fake.write_markers();
    assert!(matches!(server.ensure(), Err(ServerError::NotOurs(_))));
    // A marker written before its process started: a reused PID.
    let (_sb, fake, server) = server_living(ServerLife::Detached);
    running_detached(&fake, &server);
    let late = crate::server::isolation::FILETIME_UNIX_EPOCH + 50_000_000;
    *fake.started_at.lock().unwrap() = Some(late);
    assert!(matches!(server.ensure(), Err(ServerError::NotOurs(_))));
    // The status answering for another socket.
    let (_sb, fake, server) = server_living(ServerLife::Detached);
    running_detached(&fake, &server);
    *fake.status.lock().unwrap() = Some(
        serde_json::json!({"running": true, "socket": r"C:\elsewhere.sock",
            "capabilities": {"detached_server_daemon": false}})
        .to_string(),
    );
    assert!(matches!(server.ensure(), Err(ServerError::NotOurs(_))));
    // A kill-on-close server never adopts: anything answering refuses the start.
    let (_sb, fake, server) = server_living(ServerLife::KillOnClose);
    running_detached(&fake, &server);
    assert_eq!(server.ensure(), Err(ServerError::AlreadyRunning));
    let log = fake.log();
    assert!(
        !log.iter()
            .any(|l| l.starts_with("kill") || l.starts_with("spawn")),
        "{log:?}"
    );
}

#[test]
fn foreign_pane_is_not_adopted() {
    let (_sb, fake, server) = server_living(ServerLife::Detached);
    running_detached(&fake, &server);
    // What the server runs: the app's two panes from its last run, and one it never made.
    for (p, t) in [("p1", "t1"), ("p2", "t2"), ("p9", "t9")] {
        fake.panes.lock().unwrap().push((p.into(), t.into()));
    }
    assert!(matches!(server.ensure(), Ok(Ensured::Adopted(_))));
    let report = server
        .adopt_panes(&[("p1", "t1"), ("p2", "t5"), ("p3", "t3")])
        .unwrap();
    let ids: Vec<&str> = report.adopted.iter().map(|p| p.pane_id.as_str()).collect();
    assert_eq!(ids, ["p1"]);
    // Another terminal under the same pane id, or a pane gone, is lost.
    assert_eq!(report.lost, ["p2", "p3"]);
    assert!(server.owned().owns_pane("p1") && server.owned().owns_terminal("t1"));
    for foreign in ["p2", "p9"] {
        assert!(!server.owned().owns_pane(foreign), "{foreign}");
        assert!(server.send_text(foreign, "x").is_err(), "{foreign}");
    }
    assert!(server.send_text("p1", "x").is_ok());
    assert_eq!(
        server.list().unwrap().len(),
        1,
        "only the pane taken back is listed"
    );
}

#[test]
fn a_server_this_run_started_takes_no_pane_back() {
    for life in [ServerLife::Detached, ServerLife::KillOnClose] {
        let (_sb, fake, server) = server_living(life);
        assert!(matches!(server.ensure(), Ok(Ensured::Started(_))));
        fake.panes.lock().unwrap().push(("p1".into(), "t1".into()));
        assert!(matches!(
            server.adopt_panes(&[("p1", "t1")]),
            Err(ServerError::Refused(_))
        ));
        assert!(!server.owned().owns_pane("p1"));
    }
    // Nor one that never started.
    let (_sb, _fake, server) = server_living(ServerLife::Detached);
    assert!(server.adopt_panes(&[("p1", "t1")]).is_err());
}

// ---- the installer's stop -------------------------------------------------------

/// The installed app's server settings in `data`, living as a run's does (detached).
fn installed_in(data: &Path) -> ServerSettings {
    ServerSettings {
        life: ServerLife::Detached,
        ..settings_in(data)
    }
}

/// A fake OS for the installed server in `data` (its pipes and markers as `fake` sets
/// them), and the exit code of the installer's stop on it.
fn installer_fake(data: &Path) -> Arc<Fake> {
    let home = ServerHome::to_stop(&WindowsRules, installed_in(data), &vars()).unwrap();
    Fake::new(&home)
}

#[test]
fn stop_installed_returns_zero_when_nothing_runs() {
    let sb = test_home();
    let fake = installer_fake(&sb.data());
    let ops: Arc<dyn ServerOps> = fake.clone();
    let code = crate::server::installed::stop_on(
        &WindowsRules,
        installed_in(&sb.data()),
        &vars(),
        Some(ops),
    );
    assert_eq!(code, crate::server::installed::STOPPED);
    let log = fake.log();
    assert!(log.is_empty(), "nothing read but the pipes: {log:?}");
    // A platform that starts no server has nothing to stop.
    assert_eq!(
        crate::server::installed::stop_on(&WindowsRules, installed_in(&sb.data()), &vars(), None),
        0
    );
}

#[test]
fn stop_installed_stops_a_detached_server_another_run_left() {
    let sb = test_home();
    let fake = installer_fake(&sb.data());
    let home = ServerHome::to_stop(&WindowsRules, installed_in(&sb.data()), &vars()).unwrap();
    let probe = Server::new(home, fake.clone());
    running_detached(&fake, &probe);
    let ops: Arc<dyn ServerOps> = fake.clone();
    let code = crate::server::installed::stop_on(
        &WindowsRules,
        installed_in(&sb.data()),
        &vars(),
        Some(ops.clone()),
    );
    assert_eq!(code, 0);
    let log = fake.log();
    assert!(log.iter().any(|l| l == "run server stop"), "{log:?}");
    assert!(
        log.iter().any(|l| l.starts_with(&format!("kill {PID} "))),
        "{log:?}"
    );
    assert!(!log.iter().any(|l| l.starts_with("spawn")), "{log:?}");
}

#[test]
fn stop_installed_returns_one_when_stop_fails() {
    // Something answers the home's pipes that isn't the bundled build: never ended.
    let sb = test_home();
    let fake = installer_fake(&sb.data());
    let home = ServerHome::to_stop(&WindowsRules, installed_in(&sb.data()), &vars()).unwrap();
    running_detached(&fake, &Server::new(home, fake.clone()));
    *fake.image.lock().unwrap() = r"C:\Users\x\.herdr\bin\herdr.exe".into();
    let ops: Arc<dyn ServerOps> = fake.clone();
    let code = crate::server::installed::stop_on(
        &WindowsRules,
        installed_in(&sb.data()),
        &vars(),
        Some(ops),
    );
    assert_eq!(code, crate::server::installed::NOT_STOPPED);
    let log = fake.log();
    assert!(!log.iter().any(|l| l.starts_with("kill")), "{log:?}");
    assert!(!log.iter().any(|l| l == "run server stop"), "{log:?}");
}

#[test]
fn the_installed_home_s_running_build_is_read_from_its_launch_record_only() {
    let sb = test_home();
    let fake = installer_fake(&sb.data());
    let home = ServerHome::to_stop(&WindowsRules, installed_in(&sb.data()), &vars()).unwrap();
    running_detached(&fake, &Server::new(home.clone(), fake.clone()));
    let ops: Arc<dyn ServerOps> = fake.clone();
    let read = |ops: Option<Arc<dyn ServerOps>>| {
        crate::server::installed::running_build_on(
            &WindowsRules,
            installed_in(&sb.data()),
            &vars(),
            ops,
        )
    };
    assert_eq!(read(Some(ops.clone())), None, "no record: unknown");
    let record = launch_of(PID, Some(FP));
    fake.put(&home.launch_record(), &record);
    assert_eq!(read(Some(ops.clone())).as_deref(), Some(FP));
    // A record with no fingerprint (a dev or pinned build's) names no build.
    fake.put(&home.launch_record(), &launch_of(PID, None));
    assert_eq!(read(Some(ops.clone())), None);
    // A platform that starts no server has none running.
    fake.put(&home.launch_record(), &record);
    assert_eq!(read(None), None);
    // Once the server ended, its record names nothing that runs.
    fake.state.lock().unwrap().exited = Some(0);
    assert_eq!(read(Some(ops)), None);
    // Only read: nothing written, removed, run, started or ended, the record as it was.
    assert!(fake.log().is_empty(), "{:?}", fake.log());
    assert!(fake.calls().is_empty(), "{:?}", fake.calls());
    assert_eq!(fake.file(&home.launch_record()), Some(record));
    // A run without a home has no server, so no build.
    let demo = keitora_core::run::RunSettings::demo();
    assert_eq!(
        crate::server::installed::running_build(&demo, None, None),
        None
    );
}

#[test]
fn stop_installed_targets_the_run_settings_home() {
    use keitora_core::run::{env_names, resolve_with, DataLayout, Guard, OsDirs, RunArgs};
    let sb = test_home();
    let pin = sb.root.join("dev").join("keitora-herdr.exe");
    let base = RunArgs {
        data_dir_name: "com.example.app",
        ..RunArgs::default()
    };
    // The installed build on the profile's folders: the default layout's herdr home.
    let profile = sb.root.join("Users").join("x");
    let local = profile.join("AppData").join("Local");
    let env = |name: &str| match name {
        n if n == env_names::USERPROFILE || n == env_names::HOME => {
            Some(profile.clone().into_os_string())
        }
        n if n == env_names::LOCALAPPDATA => Some(local.clone().into_os_string()),
        _ => None,
    };
    let installed = RunArgs {
        installed: true,
        ..base.clone()
    };
    let dirs = OsDirs {
        home: Some(profile.clone()),
        config: Some(profile.join("AppData").join("Roaming")),
        data_local: Some(local.clone()),
        state: None,
    };
    let settings = resolve_with(&installed, &env, &dirs, &[], Guard::Off).unwrap();
    let data = settings.homes.as_ref().unwrap().data_dir.clone();
    let server =
        crate::server::installed::installed_server(&settings, Some(pin.clone()), None).unwrap();
    // The home the app's own sessions run on, never the old managed home `<data>\herdr`.
    assert_eq!(server.home, DataLayout::new(&data).herdr_home);
    assert_ne!(server.home, data.join("herdr"));
    assert_eq!(server.bin, pin);
    assert_eq!(server.life, ServerLife::Detached);
    // Under a `--home` root, that root's herdr home.
    let rooted = RunArgs {
        home_root: Some(sb.root.join("t")),
        ..base
    };
    let settings = resolve_with(&rooted, &|_| None, &OsDirs::default(), &[], Guard::Off).unwrap();
    let server =
        crate::server::installed::installed_server(&settings, Some(pin.clone()), None).unwrap();
    assert_eq!(server.home, settings.homes.as_ref().unwrap().herdr.home);
    assert_eq!(server.home, sb.root.join("t").join("herdr"));
    // A run without a home, or with no build to name, has no server to stop.
    let demo = keitora_core::run::RunSettings::demo();
    assert!(crate::server::installed::installed_server(&demo, Some(pin), None).is_err());
    assert!(crate::server::installed::installed_server(&settings, None, None).is_err());
    assert_eq!(
        crate::server::installed::stop_installed(&demo, None, None),
        0
    );
}

#[test]
fn stop_refuses_a_pid_that_is_no_longer_ours() {
    let (_sb, fake, server) = server_living(ServerLife::Detached);
    server.ensure().unwrap();
    // The server's PID now names another program.
    fake.images
        .lock()
        .unwrap()
        .insert(PID, r"C:\Windows\notepad.exe".into());
    fake.log.lock().unwrap().clear();
    assert!(matches!(server.stop(), Err(ServerError::NotOurs(_))));
    let log = fake.log();
    assert!(!log.iter().any(|l| l.starts_with("kill")), "{log:?}");
    assert!(!log.iter().any(|l| l == "run server stop"), "{log:?}");
}

// ---- a Test-home launch ---------------------------------------------------------

/// What the server of an app launched on a Test home starts with (the launch env, less
/// what the server drops, plus what it sets) holds only the Test home's homes: no inherited
/// herdr variable, no live home, and the server's own herdr paths in its home `<root>\herdr`.
#[test]
fn a_test_home_launch_hands_the_server_only_test_home_homes() {
    let dir = tempfile::tempdir().unwrap();
    let th = keitora_test_home::TestHome::bare(&dir.path().join("th")).unwrap();
    let vars = th.launch_env().unwrap();
    let settings = th.run_settings().unwrap();
    let homes = settings.homes.as_ref().unwrap();
    let lane = th.root().join("repos");
    let home = ServerHome::live_shell(
        quiet_gate,
        LiveShellSpec {
            rules: &WindowsRules,
            server: ServerSettings::from_homes(homes, Path::new(BIN)),
            data_dir: &homes.data_dir,
            allowed: vec![lane],
            live: &[],
            vars: &vars,
            pane_vars: real_pane_vars(),
            app_dir: None,
            update_home: None,
            cli_dir: None,
            login_path: None,
        },
    )
    .unwrap();
    assert_eq!(home.home(), th.root().join("herdr"));
    // The server's env: the app's (the launch env) less what the command removes, plus
    // what it sets.
    let mut env: BTreeMap<String, OsString> = vars
        .iter()
        .map(|(k, v)| (k.to_string_lossy().to_ascii_uppercase(), v.clone()))
        .collect();
    for (k, v) in home.server_command().unwrap().get_envs() {
        let k = k.to_string_lossy().to_ascii_uppercase();
        match v {
            Some(v) => env.insert(k, v.to_os_string()),
            None => env.remove(&k),
        };
    }
    let inside = |v: &OsString| Path::new(v).starts_with(th.root());
    let herdr: Vec<&String> = env.keys().filter(|k| k.starts_with("HERDR_")).collect();
    assert_eq!(herdr, ["HERDR_CONFIG_PATH", "HERDR_SOCKET_PATH"]);
    for k in herdr {
        assert!(inside(&env[k]), "{k}={:?}", env[k]);
    }
    // No Keitora setting of the app's but the carriers the server sets for its panes.
    for (k, v) in &env {
        if k == "KEITORA_PANE_ENV" {
            assert_eq!(v, "process");
        } else if k.starts_with("KEITORA_PANE_XDG_") {
            // Empty: the Test home sets no XDG dir, so the panes get none.
            assert!(v.is_empty() || inside(v), "{k}={v:?}");
        } else {
            assert!(!k.starts_with("KEITORA_"), "{k} reached the server");
        }
    }
    for k in [
        "USERPROFILE",
        "HOME",
        "APPDATA",
        "LOCALAPPDATA",
        "TEMP",
        "TMP",
        "CODEX_HOME",
        "CLAUDE_CONFIG_DIR",
    ] {
        let v = env.get(k).unwrap_or_else(|| panic!("{k} is missing"));
        assert!(inside(v), "{k}={v:?} is outside the Test home");
    }
}

// ---- the launch record and the build ------------------------------------------------

const OLD_BUILD: &str = "couldn't stop the old build's server";

/// The bundled build carries a fingerprint file, as a bundle does (a dev build has none).
fn bundle_build(fake: &Fake) {
    let dir = Path::new(BIN).parent().unwrap();
    fake.put(&dir.join(herdr_build::FILE), &format!("{FP}\n{BUILD}"));
}

/// The server reports `version`.
fn reports(fake: &Fake, version: Option<&str>) {
    *fake.status.lock().unwrap() = Some(
        serde_json::json!({"running": true, "version": version, "socket": fake.api,
            "capabilities": {"detached_server_daemon": false}})
        .to_string(),
    );
}

/// The record of a launch of the process `pid` (the fake's start time is its PID).
fn launch_of(pid: u32, fingerprint: Option<&str>) -> String {
    let start_time = u64::from(pid);
    launch_text(ProcessId { pid, start_time }, fingerprint, None)
}

/// The record a verified start of `server` writes: the fake's PID, the bundled build's
/// `fingerprint` and the home's start inputs.
fn started_launch(server: &Server, fingerprint: Option<&str>) -> String {
    let inputs = Some(server.home().start_inputs_digest());
    launch_text(launched(), fingerprint, inputs)
}

/// The fake's server process (its start time is its PID).
fn launched() -> ProcessId {
    ProcessId {
        pid: PID,
        start_time: u64::from(PID),
    }
}

/// The server ends, and its pipes go, on its own `server stop`.
fn stops_on_its_stop(fake: &Arc<Fake>) {
    let weak = Arc::downgrade(fake);
    *fake.probe.lock().unwrap() = Some(Box::new(move |what: &str| {
        let Some(f) = weak.upgrade() else { return };
        let stop = f.calls().last().is_some_and(|c| c == &["server", "stop"]);
        if what == "run" && stop {
            f.state.lock().unwrap().exited = Some(0);
            f.probes.lock().unwrap().clear();
            *f.pipe_pid.lock().unwrap() = None;
        }
    }));
}

/// Nothing was started, stopped, ended, written or deleted.
fn left_alone(fake: &Fake) {
    let log = fake.log();
    assert!(
        !log.iter().any(|l| [
            "spawn",
            "kill",
            "write",
            "replace",
            "remove",
            "run server stop"
        ]
        .iter()
        .any(|p| l.starts_with(p))),
        "{log:?}"
    );
}

#[test]
fn a_server_of_another_build_by_record_is_retired() {
    // The same reported version: only the record tells the builds apart.
    let (_sb, fake, server) = server_living(ServerLife::Detached);
    let launch = server.home().launch_record();
    running_detached(&fake, &server);
    bundle_build(&fake);
    reports(&fake, Some(BUILD));
    fake.put(&launch, &launch_of(PID, Some(OTHER_FP)));
    stops_on_its_stop(&fake);
    let got = server.ensure().unwrap();
    assert!(
        matches!(got, Ensured::Started(ref s) if s.pid == PID),
        "{got:?}"
    );
    let log = fake.log();
    let stop = position(&log, "run server stop");
    let forgot = position(&log, &format!("remove {}", launch.display()));
    let spawn = position(&log, "spawn_detached");
    assert!(stop < forgot && forgot < spawn, "{log:?}");
    assert!(!log.iter().any(|l| l.starts_with("kill")), "{log:?}");
    assert_eq!(
        fake.file(&launch),
        Some(started_launch(&server, Some(FP))),
        "the new one's"
    );

    // The stop-only path retires it the same way and starts nothing.
    let (_sb, fake, server) = server_living(ServerLife::Detached);
    let launch = server.home().launch_record();
    running_detached(&fake, &server);
    bundle_build(&fake);
    fake.put(&launch, &launch_of(PID, Some(OTHER_FP)));
    stops_on_its_stop(&fake);
    assert_eq!(server.stop_found(), Ok(StopFound::Stopped));
    let log = fake.log();
    assert!(log.iter().any(|l| l == "run server stop"), "{log:?}");
    assert!(
        !log.iter()
            .any(|l| l.starts_with("kill") || l.starts_with("spawn")),
        "{log:?}"
    );
    assert_eq!(fake.file(&launch), None);

    // Its own build by record is adopted, even when it reports another version.
    let (_sb, fake, server) = server_living(ServerLife::Detached);
    let launch = server.home().launch_record();
    running_detached(&fake, &server);
    bundle_build(&fake);
    fake.put(&launch, &launch_of(PID, Some(FP)));
    let got = server.ensure().unwrap();
    assert!(
        matches!(got, Ensured::Adopted(ref s) if s.pid == PID),
        "{got:?}"
    );
    left_alone(&fake);
    assert_eq!(fake.file(&launch), Some(launch_of(PID, Some(FP))));

    // A record of another PID, or of the same PID at another start, says nothing: the
    // bundled version is kept.
    let at_another_start = launch_text(
        ProcessId {
            pid: PID,
            start_time: 1,
        },
        Some(OTHER_FP),
        None,
    );
    for other in [launch_of(PID + 1, Some(OTHER_FP)), at_another_start] {
        let (_sb, fake, server) = server_living(ServerLife::Detached);
        let launch = server.home().launch_record();
        running_detached(&fake, &server);
        bundle_build(&fake);
        reports(&fake, Some(BUILD));
        fake.put(&launch, &other);
        let got = server.ensure().unwrap();
        assert!(matches!(got, Ensured::Adopted(_)), "{other}: {got:?}");
        left_alone(&fake);
    }
}

#[test]
fn a_server_of_another_version_with_no_record_is_retired() {
    let launch_version_2 =
        format!(r#"{{"version":2,"pid":{PID},"start_time":{PID},"fingerprint":"{FP}"}}"#);
    // No record, a record of no fingerprint, and one of an unknown version: the version
    // decides, and the fake reports 0.9.5, not the bundled build's.
    for record in [None, Some(launch_of(PID, None)), Some(launch_version_2)] {
        let (_sb, fake, server) = server_living(ServerLife::Detached);
        running_detached(&fake, &server);
        bundle_build(&fake);
        if let Some(r) = &record {
            fake.put(&server.home().launch_record(), r);
        }
        stops_on_its_stop(&fake);
        let got = server.ensure().unwrap();
        assert!(matches!(got, Ensured::Started(_)), "{record:?}: {got:?}");
        let log = fake.log();
        assert!(
            position(&log, "run server stop") < position(&log, "spawn_detached"),
            "{log:?}"
        );
        assert!(!log.iter().any(|l| l.starts_with("kill")), "{log:?}");
    }
    // The bundled version, or none reported, is the bundled build.
    for version in [Some(BUILD), None] {
        let (_sb, fake, server) = server_living(ServerLife::Detached);
        running_detached(&fake, &server);
        bundle_build(&fake);
        reports(&fake, version);
        let got = server.ensure().unwrap();
        assert!(matches!(got, Ensured::Adopted(_)), "{version:?}: {got:?}");
        left_alone(&fake);
    }
    // A server of another build that won't stop is refused, never ended, and nothing starts.
    for stop_only in [false, true] {
        let (_sb, fake, server) = server_living(ServerLife::Detached);
        running_detached(&fake, &server);
        bundle_build(&fake);
        let got = match stop_only {
            false => server.ensure().map(|_| ()),
            true => server.stop_found().map(|_| ()),
        };
        let why = match got {
            Err(ServerError::NotOurs(m)) => m,
            r => panic!("{r:?}"),
        };
        assert!(why.contains(OLD_BUILD) && why.contains("4242"), "{why}");
        let log = fake.log();
        assert!(log.iter().any(|l| l == "run server stop"), "{log:?}");
        assert!(
            !log.iter()
                .any(|l| l.starts_with("kill") || l.starts_with("spawn")),
            "{log:?}"
        );
    }
}

#[test]
fn an_adopt_with_no_bundled_fingerprint_never_retires() {
    let dir = Path::new(BIN).parent().unwrap();
    let bad = [
        None,
        Some(format!("{FP}\n")),
        Some(format!("{}\n{BUILD}", FP.to_uppercase())),
        Some(format!("{FP}\n{BUILD}\nmore")),
    ];
    for bundled in bad {
        // Another build by record and by version: a dev or pinned build knows no other.
        let (_sb, fake, server) = server_living(ServerLife::Detached);
        running_detached(&fake, &server);
        if let Some(text) = &bundled {
            fake.put(&dir.join(herdr_build::FILE), text);
        }
        fake.put(
            &server.home().launch_record(),
            &launch_of(PID, Some(OTHER_FP)),
        );
        reports(&fake, Some("0.1.0"));
        let got = server.ensure().unwrap();
        assert!(matches!(got, Ensured::Adopted(_)), "{bundled:?}: {got:?}");
        left_alone(&fake);
    }
}

#[test]
fn a_detached_start_writes_and_a_stop_deletes_the_launch_record() {
    let (_sb, fake, server) = server_living(ServerLife::Detached);
    let launch = server.home().launch_record();
    bundle_build(&fake);
    server.ensure().unwrap();
    let log = fake.log();
    // Written once, after the start was verified.
    let written = position(&log, &format!("replace {}", launch.display()));
    assert!(
        position(&log, "run status server --json") < written,
        "{log:?}"
    );
    assert_eq!(
        log.iter()
            .filter(|l| l.ends_with(launch_record::FILE))
            .count(),
        2,
        "the stale one deleted, the new one written: {log:?}"
    );
    assert_eq!(fake.file(&launch), Some(started_launch(&server, Some(FP))));
    server.stop().unwrap();
    assert!(
        fake.log().contains(&format!("remove {}", launch.display())),
        "{:?}",
        fake.log()
    );
    assert_eq!(fake.file(&launch), None);

    // A build with no fingerprint records the launch without one.
    let (_sb, fake, server) = server_living(ServerLife::Detached);
    let launch = server.home().launch_record();
    server.ensure().unwrap();
    assert_eq!(fake.file(&launch), Some(started_launch(&server, None)));

    // A start that fails writes none.
    let (_sb, fake, server) = server_living(ServerLife::Detached);
    let launch = server.home().launch_record();
    bundle_build(&fake);
    *fake.status.lock().unwrap() = Some(
        serde_json::json!({"running": false, "socket": fake.api,
            "capabilities": {"detached_server_daemon": false}})
        .to_string(),
    );
    assert!(server.ensure().is_err());
    assert!(
        !fake.log().iter().any(|l| l.starts_with("replace")),
        "{:?}",
        fake.log()
    );
    assert_eq!(fake.file(&launch), None);

    // A kill-on-close server ends with the app and is never adopted: it writes none.
    let (_sb, fake, server) = server_living(ServerLife::KillOnClose);
    let launch = server.home().launch_record();
    bundle_build(&fake);
    server.ensure().unwrap();
    assert!(!fake.log().iter().any(|l| l.starts_with("replace")));
    assert_eq!(fake.file(&launch), None);
}

#[test]
fn a_start_deletes_a_stale_launch_record_before_the_spawn() {
    for life in [ServerLife::Detached, ServerLife::KillOnClose] {
        let (_sb, fake, server) = server_living(life);
        let launch = server.home().launch_record();
        bundle_build(&fake);
        fake.put(&launch, &launch_of(99, Some(OTHER_FP)));
        server.ensure().unwrap();
        let log = fake.log();
        let spawn = log.iter().position(|l| l.starts_with("spawn")).unwrap();
        assert!(
            position(&log, &format!("remove {}", launch.display())) < spawn,
            "{life:?}: {log:?}"
        );
        let want = (life == ServerLife::Detached).then(|| started_launch(&server, Some(FP)));
        assert_eq!(fake.file(&launch), want, "{life:?}");
    }
}

#[test]
fn a_stop_leaves_the_launch_record_of_another_process() {
    // Only a record of what ended goes.
    let (_sb, fake, server) = server_living(ServerLife::Detached);
    let launch = server.home().launch_record();
    server.ensure().unwrap();
    fake.put(&launch, &launch_of(99, Some(FP)));
    server.stop().unwrap();
    assert_eq!(fake.file(&launch), Some(launch_of(99, Some(FP))));
}

#[test]
fn the_windows_replace_file_swaps_in_the_whole_file_and_leaves_no_temp() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("sub").join(launch_record::FILE);
    let ops = RealServerOps;
    ops.replace_file(&path, "one").unwrap();
    assert_eq!(std::fs::read_to_string(&path).unwrap(), "one");
    ops.replace_file(&path, "two").unwrap();
    assert_eq!(std::fs::read_to_string(&path).unwrap(), "two");
    let names: Vec<String> = std::fs::read_dir(path.parent().unwrap())
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    assert_eq!(names, [launch_record::FILE]);
    // A folder in the way is an error, and no temp file is left.
    let blocked = dir.path().join("blocked");
    std::fs::create_dir_all(blocked.join("inner")).unwrap();
    assert!(ops.replace_file(&blocked, "x").is_err());
    let mut left: Vec<String> = std::fs::read_dir(dir.path())
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    left.sort();
    assert_eq!(left, ["blocked", "sub"]);
}

// ---- the start inputs ---------------------------------------------------------

/// A detached server's home on `sb`, as an app launched with `v` builds it, its panes on
/// `pane_env`.
fn detached_home(sb: &Sb, v: &[(OsString, OsString)], pane_env: PaneEnv) -> ServerHome {
    let data = sb.data();
    ServerHome::live_shell(
        quiet_gate,
        LiveShellSpec {
            rules: &WindowsRules,
            server: ServerSettings {
                life: ServerLife::Detached,
                pane_env,
                ..settings_in(&data)
            },
            ..home_spec(&sb.root, &data, v)
        },
    )
    .unwrap()
}

/// What another launch of the app inherits: the same user and system, but every inherited
/// `XDG_*`, `GIT_*`, `KEITORA_*` and `HERDR_*` variable, `SHELL` and `PATH` differ (a launch
/// from a terminal pane, say).
fn another_launch_s_vars() -> Vec<(OsString, OsString)> {
    os(&[
        ("USERPROFILE", r"C:\Users\x"),
        ("SystemRoot", r"C:\Windows"),
        ("XDG_CONFIG_HOME", r"D:\scratch\config"),
        ("XDG_STATE_HOME", r"D:\scratch\state"),
        ("XDG_DATA_HOME", r"C:\Users\x\.keitora\data"),
        ("XDG_CACHE_HOME", r"D:\scratch\cache"),
        ("HERDR_SOCKET_PATH", r"C:\other.sock"),
        ("HERDR_CONFIG_PATH", r"D:\scratch\herdr.toml"),
        ("HERDR_PANE_ID", "w2:p3"),
        ("GIT_DIR", r"D:\repos\proj\.git"),
        ("GIT_WORK_TREE", r"D:\repos\proj"),
        ("KEITORA_PANE", "1"),
        ("KEITORA_HOME", r"C:\Users\x\.keitora"),
        ("KEITORA_PANE_ENV", "process"),
        ("KEITORA_PERF_TRACE", "1"),
        ("KEITORA_PANE_XDG_CONFIG_HOME", r"D:\scratch\pane"),
        ("PATH", r"C:\Windows\System32;D:\tools"),
        ("SHELL", "/usr/bin/bash"),
    ])
}

/// A launch record of the fake's server with the bundled fingerprint and `inputs`.
fn launch_with_inputs(inputs: Option<String>) -> String {
    launch_text(launched(), Some(FP), inputs)
}

/// Adopt the fake's running server with a server of `home`, whose launch record is
/// `record` (none: no record): what the adoption learned, after checking it was adopted
/// and nothing was started, stopped or written.
fn adopt_with(home: &ServerHome, record: Option<&str>) -> Started {
    let fake = Fake::new(home);
    let server = Server::new(home.clone(), fake.clone());
    running_detached(&fake, &server);
    bundle_build(&fake);
    reports(&fake, Some(BUILD));
    if let Some(r) = record {
        fake.put(&home.launch_record(), r);
    }
    let got = server.ensure().unwrap();
    left_alone(&fake);
    assert_eq!(
        fake.file(&home.launch_record()).as_deref(),
        record,
        "an adoption leaves the record as it is"
    );
    match got {
        Ensured::Adopted(s) => s,
        got => panic!("{got:?}"),
    }
}

#[test]
fn an_adopt_of_a_server_started_with_the_same_inputs_raises_nothing() {
    let sb = test_home();
    // The first launch starts the server and records what it started it with.
    let first = detached_home(&sb, &vars(), PaneEnv::Stock);
    let fake = Fake::new(&first);
    let starter = Server::new(first.clone(), fake.clone());
    bundle_build(&fake);
    let got = starter.ensure().unwrap();
    assert!(
        matches!(got, Ensured::Started(ref s) if !s.inputs_changed),
        "{got:?}"
    );
    let written = fake.file(&first.launch_record()).unwrap();
    assert!(written.contains(&first.start_inputs_digest()), "{written}");

    // That app quits and leaves it running; the app is launched again, from the same
    // environment and from one where every inherited variable differs.
    for v in [vars(), another_launch_s_vars()] {
        let again = detached_home(&sb, &v, PaneEnv::Stock);
        assert_eq!(again.start_inputs_digest(), first.start_inputs_digest());
        let server = Server::new(again.clone(), fake.clone());
        running_detached(&fake, &server);
        reports(&fake, Some(BUILD));
        fake.log.lock().unwrap().clear();
        let got = server.ensure().unwrap();
        assert!(
            matches!(got, Ensured::Adopted(ref s) if s.pid == PID && !s.inputs_changed),
            "{got:?}"
        );
        left_alone(&fake);
        assert_eq!(fake.file(&again.launch_record()), Some(written.clone()));
    }
    // The same with the panes on the process's environment: the carrier is the home's own.
    let process = detached_home(&sb, &vars(), PaneEnv::Process);
    let record = launch_with_inputs(Some(process.start_inputs_digest()));
    for v in [vars(), another_launch_s_vars()] {
        let home = detached_home(&sb, &v, PaneEnv::Process);
        assert!(!adopt_with(&home, Some(&record)).inputs_changed);
    }
}

#[test]
fn an_adopt_after_the_config_text_changed_raises_restart_advised() {
    let sb = test_home();
    let now = detached_home(&sb, &vars(), PaneEnv::Stock);
    let env: Vec<(&str, &OsStr)> = now
        .server_env()
        .iter()
        .map(|(k, v)| (k.as_str(), v.as_os_str()))
        .collect();
    let config = now.config_text();
    assert_eq!(
        launch_record::inputs_digest(&config, &env),
        now.start_inputs_digest(),
        "the digest is of the config the start writes and the variables it sets"
    );
    let resumes = config.replace(
        "resume_agents_on_restore = false",
        "resume_agents_on_restore = true",
    );
    assert_ne!(resumes, config);
    let another_shell = os(&[
        ("USERPROFILE", r"C:\Users\x"),
        ("SystemRoot", r"D:\Windows"),
    ]);
    let earlier = [
        // Another config text.
        launch_record::inputs_digest(&resumes, &env),
        // Another default shell, which is in the config.
        detached_home(&sb, &another_shell, PaneEnv::Stock).start_inputs_digest(),
        // Another fixed variable: the panes' environment carrier.
        detached_home(&sb, &vars(), PaneEnv::Process).start_inputs_digest(),
    ];
    for inputs in earlier {
        assert_ne!(inputs, now.start_inputs_digest());
        let got = adopt_with(&now, Some(&launch_with_inputs(Some(inputs.clone()))));
        assert!(got.inputs_changed, "{inputs}: {got:?}");
        assert_eq!(got.pid, PID);
        // Launched from another environment, it is still offered.
        let other = detached_home(&sb, &another_launch_s_vars(), PaneEnv::Stock);
        let got = adopt_with(&other, Some(&launch_with_inputs(Some(inputs))));
        assert!(got.inputs_changed);
    }
    // A dev or pinned build (no fingerprint, nor one in the record) is told too.
    let fake = Fake::new(&now);
    let server = Server::new(now.clone(), fake.clone());
    running_detached(&fake, &server);
    let inputs = Some(launch_record::inputs_digest(&resumes, &env));
    let record = launch_text(launched(), None, inputs);
    fake.put(&now.launch_record(), &record);
    let got = server.ensure().unwrap();
    assert!(
        matches!(got, Ensured::Adopted(ref s) if s.inputs_changed),
        "{got:?}"
    );
    left_alone(&fake);
}

#[test]
fn an_adopt_with_an_older_record_without_inputs_raises_nothing() {
    let sb = test_home();
    let home = detached_home(&sb, &vars(), PaneEnv::Stock);
    let drifted = launch_record::inputs_digest("onboarding = true\n", &[]);
    let of = |pid: u32, start_time: u64| {
        launch_text(
            ProcessId { pid, start_time },
            Some(FP),
            Some(drifted.clone()),
        )
    };
    let records = [
        // An older build's: no inputs.
        Some(launch_with_inputs(None)),
        // Another process's, or this PID's at another start.
        Some(of(PID + 1, u64::from(PID + 1))),
        Some(of(PID, 1)),
        // None at all.
        None,
    ];
    for record in records {
        let got = adopt_with(&home, record.as_deref());
        assert!(!got.inputs_changed, "{record:?}: {got:?}");
    }
    // One that can't be read: the build is then told by its version alone.
    for bad in [
        "{".to_string(),
        format!(r#"{{"version":1,"pid":{PID},"start_time":{PID},"inputs":"x"}}"#),
    ] {
        let fake = Fake::new(&home);
        let server = Server::new(home.clone(), fake.clone());
        running_detached(&fake, &server);
        fake.put(&home.launch_record(), &bad);
        let got = server.ensure().unwrap();
        assert!(
            matches!(got, Ensured::Adopted(ref s) if !s.inputs_changed),
            "{bad}: {got:?}"
        );
        left_alone(&fake);
    }
}

#[test]
fn a_fresh_start_raises_nothing() {
    let sb = test_home();
    let home = detached_home(&sb, &vars(), PaneEnv::Stock);
    // Even over a stale record of the same PID started with other inputs.
    let fake = Fake::new(&home);
    let server = Server::new(home.clone(), fake.clone());
    bundle_build(&fake);
    let stale = launch_record::inputs_digest("onboarding = true\n", &[]);
    fake.put(&home.launch_record(), &launch_with_inputs(Some(stale)));
    let got = server.ensure().unwrap();
    assert!(
        matches!(got, Ensured::Started(ref s) if !s.inputs_changed),
        "{got:?}"
    );
    assert_eq!(
        fake.file(&home.launch_record()),
        Some(launch_with_inputs(Some(home.start_inputs_digest())))
    );
    // A kill-on-close start, which writes no record, neither.
    let (_sb, _fake, server) = server_living(ServerLife::KillOnClose);
    let got = server.ensure().unwrap();
    assert!(
        matches!(got, Ensured::Started(ref s) if !s.inputs_changed),
        "{got:?}"
    );
}

/// A server on the fake OS whose start adopts a detached server another run left, its launch
/// record naming it as started with this home's inputs or, when `drifted`, with others.
/// The process the fake runs a detached server as (its start time is its PID).
pub(crate) const RUNNING: ProcessId = ProcessId {
    pid: PID,
    start_time: PID as u64,
};

/// A detached server of the bundled build running as [`RUNNING`], its launch record the text
/// `record` (none: no record), and, unless `alive`, the server ended: for the read of the
/// running build.
pub(crate) fn running_with_launch(record: Option<&str>, alive: bool) -> FakeServer {
    let sb = test_home();
    let home = detached_home(&sb, &vars(), PaneEnv::Stock);
    let fake = Fake::new(&home);
    let server = Server::new(home.clone(), fake.clone());
    running_detached(&fake, &server);
    if let Some(text) = record {
        fake.put(&home.launch_record(), text);
    }
    if !alive {
        fake.state.lock().unwrap().exited = Some(0);
    }
    let lane = sb.root.join("repos");
    FakeServer {
        _home: sb,
        server,
        lane,
        pane_env: pane_env(),
    }
}

pub(crate) fn adopting_server(drifted: bool) -> FakeServer {
    let sb = test_home();
    let home = detached_home(&sb, &vars(), PaneEnv::Stock);
    let fake = Fake::new(&home);
    let server = Server::new(home.clone(), fake.clone());
    running_detached(&fake, &server);
    let inputs = match drifted {
        true => launch_record::inputs_digest("onboarding = true\n", &[]),
        false => home.start_inputs_digest(),
    };
    fake.put(&home.launch_record(), &launch_with_inputs(Some(inputs)));
    let lane = sb.root.join("repos");
    FakeServer {
        _home: sb,
        server,
        lane,
        pane_env: pane_env(),
    }
}
