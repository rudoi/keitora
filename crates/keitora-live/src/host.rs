//! The home's server as the backend's [`SessionHost`] and [`PaneIo`]: [`LiveHost`].
//!
//! A run on a home builds ONE [`Server`] from the home's lanes ([`home_host`]) and shares
//! it: the backend gets it as its session host and its pane verbs (and starts it as its
//! session worker's first job), and the app attaches its panes to the same server's
//! owned-pane port. The host tells the backend (and the app's shell) when the server exits
//! by itself, never when it was stopped on purpose.
//!
//! [`crate::sessions::fake::FakeHost`] is the other host; both pass the same contract
//! (`sessions_host_contract`).

use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use keitora_core::locks::lock;

use crate::server::lifecycle::{Ensured, Server, ServerError, Started, Stopped};
use crate::sessions::{
    AgentArgs, HostError, HostPane, HostStart, HostStatus, PaneIo, PaneKey, PaneProcesses,
    ProcessImage, SessionHost,
};

/// A server error as the backend's host error: anything that isn't the home's own server,
/// or a refused argument, is a refusal; a server that isn't running is down.
pub fn host_error(e: ServerError) -> HostError {
    let text = e.to_string();
    match e {
        ServerError::Refused(_) | ServerError::NotOurs(_) | ServerError::AlreadyRunning => {
            HostError::Refused(text)
        }
        ServerError::Down(_) => HostError::Down(text),
        ServerError::Isolation(_) | ServerError::Herdr(_) => HostError::Failed(text),
    }
}

/// What tells the shell and the backend the server went away by itself (not by a stop).
struct Watch {
    /// Bumped by every deliberate stop, so its exit isn't reported as a failure.
    epoch: AtomicU64,
    tx: async_channel::Sender<Option<i32>>,
    rx: async_channel::Receiver<Option<i32>>,
    gone: Mutex<Option<String>>,
    /// The backend's ears for an exit of the running server (taken by the exit, dropped
    /// by a stop). Its lock also guards `gone` against a listener added mid-exit.
    listeners: Mutex<Vec<std::sync::mpsc::Sender<String>>>,
    /// What the running server's start learned.
    started: Mutex<Option<Started>>,
}

impl Watch {
    /// The server started at `epoch` exited with `code`: unless a stop came first, the
    /// shell and every listener hear it.
    fn heard_exit(&self, epoch: u64, code: Option<i32>) {
        if self.epoch.load(Ordering::SeqCst) != epoch {
            return;
        }
        let why = format!("the server exited ({code:?})");
        let mut listeners = lock(&self.listeners);
        *lock(&self.gone) = Some(why.clone());
        let _ = self.tx.try_send(code);
        for l in listeners.drain(..) {
            let _ = l.send(why.clone());
        }
    }
}

/// How a bounded stop ([`LiveHost::stop_within`]) came out.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum StopOutcome {
    Stopped,
    Failed(String),
    /// Still stopping on its own thread when the wait ran out.
    Stopping,
    /// No thread could be started to stop it.
    NoThread(String),
}

/// The home's server as the real backend's [`SessionHost`] and [`PaneIo`]: every call goes
/// through the server's own ownership check.
#[derive(Clone)]
pub struct LiveHost {
    server: Arc<Server>,
    watch: Arc<Watch>,
}

impl LiveHost {
    pub fn new(server: Server) -> Self {
        Self::shared(Arc::new(server))
    }

    /// The host over a server the caller also holds (a test stops it on its own).
    pub fn shared(server: Arc<Server>) -> Self {
        let (tx, rx) = async_channel::bounded(1);
        Self {
            server,
            watch: Arc::new(Watch {
                epoch: AtomicU64::new(0),
                tx,
                rx,
                gone: Mutex::new(None),
                listeners: Mutex::new(Vec::new()),
                started: Mutex::new(None),
            }),
        }
    }

    /// The server itself (its home, its owned-pane port).
    pub fn server(&self) -> &Arc<Server> {
        &self.server
    }

    /// One message once the running server exits by itself (never for a stop): what the
    /// app's shell waits on.
    pub fn exits(&self) -> async_channel::Receiver<Option<i32>> {
        self.watch.rx.clone()
    }

    /// Why the server went, once it exited by itself; `None` while it runs or after a stop.
    pub fn gone(&self) -> Option<String> {
        lock(&self.watch.gone).clone()
    }

    /// Forward the running server's exit to the shell, unless a stop comes first.
    fn watch_exit(&self) {
        let rx = match self.server.exit_signal() {
            Ok(rx) => rx,
            Err(e) => {
                eprintln!("keitora-app: no watch on the home's terminal server: {e}");
                return;
            }
        };
        let watch = Arc::clone(&self.watch);
        let epoch = watch.epoch.load(Ordering::SeqCst);
        let spawned = std::thread::Builder::new()
            .name("home-server-watch".into())
            .spawn(move || {
                let Ok(code) = rx.recv_blocking() else { return };
                watch.heard_exit(epoch, code);
            });
        if let Err(e) = spawned {
            eprintln!("keitora-app: no watch on the home's terminal server: {e}");
        }
    }

    /// Stop the server on purpose: its exit is not a failure, and nobody hears of it.
    pub fn stop_server(&self) -> Result<(), ServerError> {
        self.watch.epoch.fetch_add(1, Ordering::SeqCst);
        lock(&self.watch.listeners).clear();
        *lock(&self.watch.started) = None;
        self.server.stop()
    }

    /// Stop the server on a thread of its own, waiting up to `wait` for the outcome (the
    /// app's end never waits the seconds a `server stop` may take).
    pub fn stop_within(&self, wait: Duration) -> StopOutcome {
        let host = self.clone();
        wait_for_stop(move || host.stop_server(), wait)
    }

    /// Stop the home's server for an update, whoever started it (this run's, or a detached
    /// one an earlier run left): its exit is not a failure, and nobody hears of it.
    pub fn stop_for_update(&self) -> Result<(), ServerError> {
        self.watch.epoch.fetch_add(1, Ordering::SeqCst);
        lock(&self.watch.listeners).clear();
        *lock(&self.watch.started) = None;
        self.server.stop_found().map(drop)
    }

    /// The build of the home's running server by its launch record, whoever started it:
    /// `None` when nothing names a live process's build ([`Server::running_build`]).
    pub fn running_build(&self) -> Option<String> {
        self.server.running_build()
    }

    /// What the running server's start learned; `None` while none runs.
    pub fn started(&self) -> Option<Started> {
        lock(&self.watch.started).clone()
    }

    /// What the last stop found.
    pub fn last_stop(&self) -> Option<Stopped> {
        self.server.last_stop()
    }

    /// The last `lines` of a pane this server made, as plain text (a failed smoke step's
    /// dump), through the server's ownership-checked read.
    pub fn read_pane(&self, pane_id: &str, lines: u32) -> Result<String, String> {
        self.server.read(pane_id, lines).map_err(|e| e.to_string())
    }
}

/// Run `stop` on a thread of its own and report its outcome, or that it is still running
/// once `wait` has passed.
fn wait_for_stop(
    stop: impl FnOnce() -> Result<(), ServerError> + Send + 'static,
    wait: Duration,
) -> StopOutcome {
    let (tx, rx) = std::sync::mpsc::channel();
    let spawned = std::thread::Builder::new()
        .name("home-server-stop".into())
        .spawn(move || {
            let _ = tx.send(stop());
        });
    if let Err(e) = spawned {
        return StopOutcome::NoThread(e.to_string());
    }
    match rx.recv_timeout(wait) {
        Ok(Ok(())) => StopOutcome::Stopped,
        Ok(Err(e)) => StopOutcome::Failed(e.to_string()),
        Err(_) => StopOutcome::Stopping,
    }
}

impl SessionHost for LiveHost {
    fn rules(&self) -> &'static dyn crate::server::platform::PlatformRules {
        self.server.home().rules()
    }

    /// Start the server, or adopt the detached one an earlier run left; what the start
    /// learned is the status (no second call).
    fn start(&self) -> Result<HostStatus, HostError> {
        let ensured = self.server.ensure().map_err(host_error)?;
        let how = match ensured {
            Ensured::Adopted(_) => HostStart::Adopted,
            Ensured::Started(_) => HostStart::Started,
        };
        keitora_probe_counters::stamps::stamp(match how {
            HostStart::Adopted => "server_adopted",
            HostStart::Started => "server_started",
        });
        let started = ensured.into_started();
        eprintln!(
            "keitora-app: the home's terminal server runs as pid {} ({})",
            started.pid,
            match how {
                HostStart::Adopted => "adopted",
                HostStart::Started => "started",
            }
        );
        let status = HostStatus {
            running: true,
            pid: Some(started.pid),
            version: started.version.clone(),
            how,
            restart_advised: started.inputs_changed,
        };
        *lock(&self.watch.started) = Some(started);
        *lock(&self.watch.gone) = None;
        self.watch_exit();
        Ok(status)
    }

    fn status(&self) -> Result<HostStatus, HostError> {
        let s = self.server.status().map_err(host_error)?;
        Ok(HostStatus {
            running: s.running,
            pid: lock(&self.watch.started).as_ref().map(|s| s.pid),
            version: s.version,
            how: HostStart::default(),
            restart_advised: false,
        })
    }

    fn no_agent_shell(&self) -> Option<String> {
        self.server
            .home()
            .agent_shell(None)
            .err()
            .map(|e| e.to_string())
    }

    fn login_path(&self) -> Option<crate::login_env::LoginPath> {
        self.server.home().login_path().cloned()
    }

    fn create(
        &self,
        cwd: &Path,
        env: &[(String, OsString)],
        agent: Option<&Path>,
    ) -> Result<HostPane, HostError> {
        let p = self.server.create(cwd, env, agent).map_err(host_error)?;
        Ok(HostPane {
            pane_id: p.pane_id,
            terminal_id: p.terminal_id,
        })
    }

    fn run_agent(&self, pane: &HostPane, exe: &Path, args: AgentArgs) -> Result<(), HostError> {
        let tail: Vec<&str> = args.words().iter().map(String::as_str).collect();
        self.server
            .run_agent(&pane.pane_id, exe, &tail)
            .map_err(host_error)
    }

    fn close(&self, pane: &HostPane) -> Result<(), HostError> {
        self.server.close(&pane.pane_id).map_err(host_error)
    }

    fn list(&self) -> Result<Vec<HostPane>, HostError> {
        let panes = self.server.list().map_err(host_error)?;
        Ok(panes
            .into_iter()
            .map(|p| HostPane {
                pane_id: p.pane_id,
                terminal_id: p.terminal_id,
            })
            .collect())
    }

    fn agents(&self) -> Result<Vec<keitora_core::herdr_agents::AgentInfo>, HostError> {
        self.server.agents().map_err(host_error)
    }

    fn adopt(&self, saved: &[HostPane]) -> Result<Vec<HostPane>, HostError> {
        let ids: Vec<(&str, &str)> = saved
            .iter()
            .map(|p| (p.pane_id.as_str(), p.terminal_id.as_str()))
            .collect();
        let report = self.server.adopt_panes(&ids).map_err(host_error)?;
        Ok(report
            .adopted
            .into_iter()
            .map(|p| HostPane {
                pane_id: p.pane_id,
                terminal_id: p.terminal_id,
            })
            .collect())
    }

    fn stop(&self) -> Result<(), HostError> {
        self.stop_server().map_err(host_error)
    }

    /// The running server's exit, as the shell hears it (never a stop's).
    fn exited(&self) -> Option<std::sync::mpsc::Receiver<String>> {
        let (tx, rx) = std::sync::mpsc::channel();
        let mut listeners = lock(&self.watch.listeners);
        match lock(&self.watch.gone).clone() {
            Some(why) => {
                let _ = tx.send(why);
            }
            None => listeners.push(tx),
        }
        Some(rx)
    }
}

/// The home server's pane verbs, each behind its own ownership check.
impl PaneIo for LiveHost {
    fn send_text(&self, pane: &HostPane, text: &str) -> Result<(), HostError> {
        self.server
            .send_text(&pane.pane_id, text)
            .map_err(host_error)
    }

    fn send_keys(&self, pane: &HostPane, key: PaneKey) -> Result<(), HostError> {
        self.server
            .send_keys(&pane.pane_id, key.wire())
            .map_err(host_error)
    }

    fn paste_chunk(&self, pane: &HostPane, chunk: &str) -> Result<(), HostError> {
        self.server
            .paste_chunk(&pane.pane_id, chunk)
            .map_err(host_error)
    }

    fn agent_prompt(&self, pane: &HostPane, text: &str) -> Result<(), HostError> {
        self.server
            .agent_prompt(&pane.pane_id, text)
            .map_err(host_error)
    }

    fn read(&self, pane: &HostPane, lines: u32) -> Result<String, HostError> {
        self.server.read(&pane.pane_id, lines).map_err(host_error)
    }

    fn processes(&self, pane: &HostPane) -> Result<PaneProcesses, HostError> {
        let info = self
            .server
            .process_info(&pane.pane_id)
            .map_err(host_error)?;
        Ok(PaneProcesses {
            shell_pid: info.shell_pid,
            pids: info.pids,
        })
    }

    fn image_of(&self, pid: u32) -> Option<ProcessImage> {
        self.server
            .process_image(pid)
            .map(|image| ProcessImage { image })
    }
}

/// The home folders a home's server must stay clear of: the machine's real homes
/// (`keitora_core::run::real_homes`) less the run's own data folder `data`, which holds the
/// server (on the user's own home it is one of them).
pub fn clear_of(real_homes: Vec<PathBuf>, data: &Path) -> Vec<PathBuf> {
    real_homes.into_iter().filter(|h| h != data).collect()
}

/// The shell-lane server for the home `lanes` describes: the bundled (or `pin`ned) build
/// beside the app's `exe`, its home in the run's data folder, panes only in the lanes'
/// worktrees, every create behind the live gate (read through the registry's pinned herdr).
/// The server starts from the environment the Run settings `settings` give the app's
/// children, clear of the folders `live`. Windows and macOS.
///
/// On a Mac it only builds the question for the login shell's `PATH` (`LoginPath`); the
/// session worker's start asks it.
#[cfg(any(windows, target_os = "macos"))]
pub fn home_host(
    lanes: &crate::ServerLanes,
    pin: Option<PathBuf>,
    live: &[PathBuf],
    settings: &keitora_core::run::RunSettings,
    exe: Option<&Path>,
) -> Result<LiveHost, String> {
    use crate::server::isolation::RealLiveReads;
    use crate::server::lifecycle::{LiveGate, LiveShellSpec, RealServerOps};
    use crate::server::ServerSettings;
    use keitora_core::herdr_bundle::{bundled_or_pinned, runnable};
    let homes = settings
        .homes
        .as_ref()
        .ok_or("a run without a home has no terminal server")?;
    let bin = bundled_or_pinned(pin, exe).ok_or("no bundled keitora-herdr beside the app")?;
    runnable(&bin)?;
    #[cfg(windows)]
    let vars: Vec<(OsString, OsString)> = settings.spawn_env.pairs().to_vec();
    // The home's tools ask the login shell once for the whole run; without them the server
    // asks it itself.
    #[cfg(target_os = "macos")]
    let tools = lanes.login_tools.clone();
    #[cfg(target_os = "macos")]
    let (vars, login_path) = mac_shell(
        homes.agents == keitora_core::run::AgentDiscovery::Machine,
        settings.spawn_env.pairs(),
        crate::login_env::account_shell,
        move |shell, env| match &tools {
            Some(tools) => tools.login_answer().map(OsString::from),
            None => crate::login_env::shell_path(shell, crate::login_env::PROBE_LIMIT, env),
        },
    )?;
    #[cfg(windows)]
    let cli_base = homes.managed_cli_base.clone();
    #[cfg(target_os = "macos")]
    let data_dir = homes.data_dir.clone();
    // Read the live machine only for a home that passes its own checks. The panes pass the
    // live gate and carry the home's Keitora variables.
    let pane_vars = lanes
        .pane_vars
        .iter()
        .map(|(k, v)| (k.to_string(), v.clone()))
        .collect();
    let keitora_home = homes.keitora_home.clone();
    let gate_vars = vars.clone();
    let gate = || {
        RealLiveReads::new(&keitora_home, lanes.herdr_pin.clone(), &gate_vars)
            .map(|r| LiveGate::new(Arc::new(r)))
    };
    let spec = LiveShellSpec {
        rules: crate::server::platform::current(),
        server: ServerSettings::from_homes(homes, &bin),
        data_dir: &homes.data_dir,
        allowed: lanes.lanes.iter().map(|l| l.dir.clone()).collect(),
        live,
        vars: &vars,
        pane_vars,
        // A lane runs the user's own CLI, never one in the app's install folder.
        app_dir: exe.and_then(Path::parent).map(Path::to_path_buf),
        // An agent CLI's update pane opens in the user's home.
        update_home: Some(homes.user.home.clone()),
        // Real projects' panes start their PATH with the managed keitora CLI's folder (the
        // installed Keitora's identity only), mirrored (on a Mac: linked) at the first pane.
        #[cfg(windows)]
        cli_dir: Some(crate::server::agent::CliDir::new(move || {
            crate::managed_cli::pane_cli_dir(cli_base.clone())
        })),
        #[cfg(target_os = "macos")]
        cli_dir: Some(crate::server::agent::CliDir::new(move || {
            crate::managed_cli::pane_cli_dir_for_data(&data_dir)
        })),
        #[cfg(windows)]
        login_path: None,
        #[cfg(target_os = "macos")]
        login_path: Some(login_path),
    };
    let server = Server::live(gate, spec, Arc::new(RealServerOps)).map_err(|e| e.to_string())?;
    Ok(LiveHost::new(server))
}

/// The variables and `PATH` a Mac's server starts with, from the Run settings' `pairs`. A
/// run on the machine's own agents takes the account's shell and the `PATH` that shell sets
/// up. Any other run (a Test home) takes its own `SHELL` and `PATH`, and asks nothing.
#[cfg(target_os = "macos")]
fn mac_shell(
    machine: bool,
    pairs: &[(OsString, OsString)],
    account: impl FnOnce() -> Option<PathBuf>,
    probe: impl Fn(&Path, &[(OsString, OsString)]) -> Result<OsString, String> + Send + Sync + 'static,
) -> Result<(Vec<(OsString, OsString)>, crate::login_env::LoginPath), String> {
    use crate::login_env::{login_shell_env, LoginPath};
    let account = if machine { account() } else { None };
    let (shell, vars) = login_shell_env(account, pairs)?;
    let own = pairs
        .iter()
        .find(|(k, _)| k == "PATH")
        .map(|(_, v)| v.clone());
    let path = if machine {
        let env = vars.clone();
        LoginPath::new(move || probe(&shell, &env), own)
    } else {
        LoginPath::own(own)
    };
    Ok((vars, path))
}

#[cfg(not(any(windows, target_os = "macos")))]
pub fn home_host(
    _: &crate::ServerLanes,
    _: Option<PathBuf>,
    _: &[PathBuf],
    _: &keitora_core::run::RunSettings,
    _: Option<&Path>,
) -> Result<LiveHost, String> {
    Err("the home's terminal server runs on Windows and macOS only for now".into())
}

#[cfg(test)]
#[path = "host_tests.rs"]
mod tests;
