//! The home's own keitora-herdr server: the server a run's sessions live on, and nothing
//! else.
//!
//! - [`ServerHome`] is its home, the one its [`ServerSettings`] name (`<data>\live-herdr\herdr`
//!   in the run's data folder by default). Building one checks that the home neither is,
//!   holds nor lies in a live home (the caller's list, plus `%USERPROFILE%\.keitora`,
//!   `%USERPROFILE%\.herdr` and `%KEITORA_HOME%`), that the home and the bundled build's
//!   folder don't overlap, and that both pipe names differ from the user's other Keitora ones.
//! - [`Server::ensure`] starts the server, or adopts one already running. With
//!   [`ServerLife::KillOnClose`] (a test launcher's choice) it never adopts: anything
//!   answering either of its pipes refuses the start, and the server starts suspended in a
//!   kill-on-close Job, resuming only once it is in the Job. With [`ServerLife::Detached`]
//!   (the default: the server outlives the app) it adopts a server that passes every
//!   ownership check (its pipe's PID runs the bundled build, both markers name it and were
//!   written after it started, and the status answers on our socket), never one that fails
//!   any; otherwise it starts one detached, with no Job. [`Server::adopt_panes`] then takes
//!   back the panes the last run recorded, by both ids. A start rewrites the config every
//!   time (session restore of agents off, `cmd.exe` as the shell), deletes the session
//!   files (so nothing is restored) and any stale markers a crashed server left, checks
//!   both markers name the child and, in a Job, that the server did not hand off to a
//!   detached daemon (a detached start is one, as herdr reports it), and logs the start
//!   ([`started_log_line`]).
//! - Every call after that runs the ownership check first: the server still runs, its pipe's
//!   PID is the server's, that PID is in the Job (or, detached, still started when it did),
//!   and its image is the bundled build. Any doubt refuses before a process is built.
//! - [`Server::stop`] is `server stop` (after the check), then `TerminateJobObject`; a
//!   detached server is checked again before it is ended, and a PID that is no longer ours
//!   is never ended. It never waits on other processes that run from the build's folder.
//! - Calls are typed and go through their own allowlist ([`classify_call`]): `workspace
//!   create --cwd --env` with the home's pane variables only, `pane run` of a quoted absolute
//!   path to the user's own agent CLI (with a tail in the live grammar), `pane close`, `pane
//!   send-text`, `pane send-keys`, `pane read` and `pane process-info` of this server's panes,
//!   `pane list`, `status server --json` and `server stop`. The live client
//!   ([`crate::server::herdr::LiveReadOnly`]) and the general allowlist ([`crate::server::owned::classify`])
//!   refuse these shapes.
//! - A home has a [`HomeScope`]: panes only in its lanes' worktrees, every create first
//!   passing the live gate ([`crate::server::gate`]), and the user's own Claude, Codex or
//!   Antigravity ([`LiveAgents`]): a vetted path ([`check_live_agent_path`]), the live grammar
//!   ([`live_tail_ok`]), the CLI's folder first on the pane's `PATH`, and the gate checked
//!   again before the line is typed. The server drops the starting process's `KEITORA_*` and
//!   `GIT_*` settings.
//!
//! The OS work sits behind [`ServerOps`], so every test runs with fakes.

use std::collections::HashMap;
use std::ffi::{OsStr, OsString};
use std::fmt;
use std::io;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{Arc, Mutex, MutexGuard};

use keitora_core::locks::lock;
use std::time::Duration;

use keitora_stream::{PipePort, StreamPort};
use serde_json::Value;

pub use crate::server::agent::{
    agent_pane_path, check_live_agent_path, is_plain_drive_dir, live_agent_forbidden, live_tail_ok,
    pane_path_front, resume_id, vet_live_agent, CliDir, LiveAgentPath, LiveAgents,
    AGENT_EXIT_SUFFIX, AGENT_METACHARS, LIVE_AGENT_STEMS, RESUME_ID_MAX,
};
use crate::server::agent::{has_relative_part, is_drive_path, live_stem};
use crate::server::herdr::{
    configure_command, interpret_json, interpret_raw, is_under, keitora_home, lookup,
    normalize_path, parse_pane, HerdrEnv, HerdrError, PaneInfo, RawOutput, ServerStatus,
    CREATE_DEADLINE, QUICK_DEADLINE, STATUS_DEADLINE,
};
use crate::server::isolation::filetime_unix_nanos;
use crate::server::isolation::{
    parse_marker, parse_status, pipe_name, same_pipe, server_command, IsolatedTarget,
    IsolationError, PipeProbe, ProcessFacts, ServerProcess, SocketPaths,
};
use crate::server::ops::ServerOps;
use crate::server::owned::OwnedPanes;
use crate::server::paths::ServerPaths;
use crate::server::scratch_source::OwnedPort;
use crate::server::settings::{PaneEnv, ServerLife, ServerSettings};

/// The longest pipe name a home accepts.
pub const PIPE_MAX: usize = 240;
/// The variable (and its value) a server may be started with to ask the fork to build its
/// panes from the server's own environment alone, without the Windows registry's machine
/// and user environment laid over it. The fork strips it from what its panes see and matches
/// the value exactly (lower case); any other value keeps its stock behaviour. A server whose
/// settings ask for [`PaneEnv::Process`] is started with it, set after the scrub.
pub const PANE_ENV_CARRIER: Option<(&str, &str)> = Some(("KEITORA_PANE_ENV", "process"));
/// How long one agent prompt call may take: its text, the server's delayed Enter and a
/// loaded server's turn.
pub const PROMPT_DEADLINE: Duration = Duration::from_secs(20);
/// The most text one `pane send-text` may carry, in bytes.
pub const SEND_TEXT_MAX: usize = 8 * 1024;
/// The most lines one `pane read` may ask for.
pub const READ_LINES_MAX: u32 = 2000;
/// The keys `pane send-keys` may press, as herdr names them.
pub const SEND_KEYS: [&str; 3] = ["Enter", "Escape", "C-c"];

const POLL: Duration = Duration::from_millis(100);
/// How many polls a start waits for the markers (15 s).
const START_POLLS: u32 = 150;
/// How many polls a stop waits for the Job to empty (3 s).
const STOP_POLLS: u32 = 30;
/// How long `server stop` may take.
const STOP_DEADLINE: Duration = Duration::from_secs(3);

/// The server's config, rewritten on every start: no onboarding or update checks, no agent
/// resume on restore, and `cmd_exe` as every pane's shell (no profile scripts).
pub fn server_config(cmd_exe: &Path) -> String {
    format!(
        "onboarding = false\n\n[update]\nversion_check = false\nmanifest_check = false\n\n\
         [terminal]\ndefault_shell = '{}'\n\n[session]\nresume_agents_on_restore = false\n",
        cmd_exe.display()
    )
}

// ---- errors -----------------------------------------------------------------

/// What a server call can fail with.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ServerError {
    /// The home, an argument or a call shape is refused; nothing ran.
    Refused(String),
    /// Something already answers the server's pipe; nothing was started or stopped.
    AlreadyRunning,
    /// What answers the server's pipe is not this server; nothing was sent to it.
    NotOurs(String),
    /// The server isn't running.
    Down(String),
    /// Starting it in its Job failed.
    Isolation(IsolationError),
    /// A herdr call failed.
    Herdr(HerdrError),
}

impl fmt::Display for ServerError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ServerError::Refused(m) => write!(f, "refused: {m}"),
            ServerError::AlreadyRunning => write!(f, "a server already runs in this home"),
            ServerError::NotOurs(m) => write!(f, "not this home's server: {m}"),
            ServerError::Down(m) => write!(f, "the home's server is not running: {m}"),
            ServerError::Isolation(e) => write!(f, "{e}"),
            ServerError::Herdr(e) => write!(f, "{e}"),
        }
    }
}

impl std::error::Error for ServerError {}

pub(crate) fn refused(why: impl Into<String>) -> ServerError {
    ServerError::Refused(why.into())
}

fn from_herdr(e: HerdrError) -> ServerError {
    match e {
        HerdrError::Refused(m) => ServerError::Refused(m),
        e => ServerError::Herdr(e),
    }
}

// ---- home -------------------------------------------------------------------

/// Whether `a` is, holds, or lies under `b`: as written, or where they are on disk (one
/// spelled with an 8.3 short name, a link or another case is still the same folder).
pub(crate) fn overlaps(a: &Path, b: &Path) -> bool {
    use keitora_tasks::path_key::under;
    let (ta, tb) = (a.to_string_lossy(), b.to_string_lossy());
    is_under(&ta, &tb) || is_under(&tb, &ta) || under(a, b) || under(b, a)
}

/// What a server's home serves: a pane only in one of the `allowed` worktrees (or an agent
/// CLI's update pane in the user's home), every create first passing the live `gate`
/// ([`crate::server::gate`]), and the user's own agent CLIs (`agents`). The gate is part of the
/// scope, so no home exists without it.
#[derive(Debug, Clone)]
pub struct HomeScope {
    allowed: Vec<PathBuf>,
    gate: LiveGate,
    agents: LiveAgents,
}

/// The variable an agent update pane gets set to `1`: `cmd` then never looks for a typed
/// program in the pane's current folder first. A bare `npm` or `claude` could run one found
/// there; this build types only absolute, vetted programs, and sets it too.
pub const NO_CWD_EXE: (&str, &str) = ("NoDefaultCurrentDirectoryInExePath", "1");

/// A home's reads of the live machine, for the live gate ([`crate::server::gate::lane_gate`]).
#[derive(Clone)]
pub struct LiveGate {
    reads: Arc<dyn crate::server::gate::LiveReads + Send + Sync>,
}

impl std::fmt::Debug for LiveGate {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("LiveGate(..)")
    }
}

impl LiveGate {
    /// The gate over `reads` ([`crate::server::gate::lane_gate`]).
    pub fn new(reads: Arc<dyn crate::server::gate::LiveReads + Send + Sync>) -> LiveGate {
        LiveGate { reads }
    }

    /// The gate for a lane in `cwd`: cmd's AutoRun unset, and no live pane in or above it.
    fn check(&self, cwd: &Path) -> Result<crate::server::gate::LaneFacts, ServerError> {
        let reads = self.reads.as_ref();
        crate::server::gate::autorun_clear(reads).map_err(refused)?;
        crate::server::gate::lane_gate(reads, cwd).map_err(refused)
    }
}

/// The live reads of a home with no lane ([`ServerHome::to_stop`]): it opens no pane, so
/// nothing is ever read and every read fails.
struct NoLanes;

impl crate::server::gate::LiveReads for NoLanes {
    fn markers(
        &self,
    ) -> (
        Option<crate::server::isolation::Marker>,
        Option<crate::server::isolation::Marker>,
    ) {
        (None, None)
    }
    fn process(&self, _: u32) -> Option<ProcessFacts> {
        None
    }
    fn pipe_probe(&self) -> PipeProbe {
        PipeProbe::Present
    }
    fn live_api_socket(&self) -> PathBuf {
        PathBuf::new()
    }
    fn status(&self) -> Result<ServerStatus, String> {
        Err(NO_LANES.into())
    }
    fn pane_list(&self) -> Result<(usize, Vec<PaneInfo>), String> {
        Err(NO_LANES.into())
    }
    fn autorun(&self) -> Result<Vec<String>, String> {
        Err(NO_LANES.into())
    }
    fn canonical(&self, _: &Path) -> Option<PathBuf> {
        None
    }
}

/// Why a home built only to stop its server reads nothing.
const NO_LANES: &str = "a home built to stop its server opens no pane";

/// Where a home lives and what it may open: the `server` settings (its build, its home and
/// how it lives), the run's data folder `data_dir`, the lanes' `allowed` worktrees,
/// every live home the caller knows (`live`), the process env (`vars`) and the panes'
/// variables (`pane_vars`). A lane may run the user's own CLI, never from the app's install
/// folder (`app_dir`) or any folder of the run.
pub struct LiveShellSpec<'a> {
    pub server: ServerSettings,
    pub data_dir: &'a Path,
    pub allowed: Vec<PathBuf>,
    pub live: &'a [PathBuf],
    pub vars: &'a [(OsString, OsString)],
    /// Exactly the variables every pane carries (the Keitora pane marker and `keitora` CLI,
    /// and the user's Keitora homes when set): with the app's own `PATH` and the user's
    /// own XDG dirs, an agent typed into one runs as from any terminal.
    pub pane_vars: Vec<(String, OsString)>,
    pub app_dir: Option<PathBuf>,
    /// The user's home: where an agent CLI's update pane opens (no agent, the lanes' pane
    /// variables, the live gate on it). `None`: no update pane.
    pub update_home: Option<PathBuf>,
    /// The managed `keitora` CLI's folder, first on every pane's `PATH` ([`CliDir`]).
    /// `None`: panes keep the `PATH` they'd have without it.
    pub cli_dir: Option<CliDir>,
}

/// The fork reads these on the server and gives panes the user's XDG dirs (empty: unset).
pub const PANE_XDG_CARRIERS: [(&str, &str); 2] = [
    ("KEITORA_PANE_XDG_CONFIG_HOME", "XDG_CONFIG_HOME"),
    ("KEITORA_PANE_XDG_STATE_HOME", "XDG_STATE_HOME"),
];

/// Have the server hand its panes the user's own XDG dirs from `vars` (empty: unset), through
/// the fork's carriers, instead of the server's private ones.
fn hand_user_xdg(env: &mut HerdrEnv, vars: &[(OsString, OsString)]) {
    for (carrier, xdg) in PANE_XDG_CARRIERS {
        let user = lookup(vars, xdg)
            .map(OsStr::to_os_string)
            .unwrap_or_default();
        env.set_var(carrier, user);
    }
}

/// Whether an inherited variable is dropped from the server's environment: every Keitora
/// and git setting of the process that starts it (the pane's own are set afresh).
fn is_scrubbed(name: &str) -> bool {
    let up = name.to_ascii_uppercase();
    up.starts_with("KEITORA_") || up.starts_with("GIT_")
}

/// The server's home, sockets and env.
#[derive(Debug, Clone)]
pub struct ServerHome {
    env: HerdrEnv,
    /// Where the server's files are, derived once from its settings.
    paths: ServerPaths,
    sockets: SocketPaths,
    root: PathBuf,
    cmd_exe: PathBuf,
    scope: HomeScope,
    /// The panes' exact variables (no `PATH`: the pane keeps the server's).
    pane_vars: Vec<(String, OsString)>,
    /// The managed CLI folder ([`CliDir`]), with the server's own `PATH` that a pane's `PATH`
    /// extends behind it.
    cli_dir: Option<(CliDir, Option<OsString>)>,
    /// Whether the server ends with this process or outlives it.
    life: ServerLife,
}

impl ServerHome {
    /// The home the spec's server settings name: no overlap with a live home or the build's
    /// folder, pipes unlike the user's other Keitora ones.
    /// Panes may open only in `allowed` worktrees, carry exactly the spec's pane variables,
    /// and run the user's own CLI. Every create passes the gate `gate` makes. It is made only
    /// once every check here has passed, so a home refused for itself never reads the live
    /// machine; a gate that can't be made (no live home to read) refuses the home too.
    pub fn live_shell(
        gate: impl FnOnce() -> Result<LiveGate, String>,
        spec: LiveShellSpec<'_>,
    ) -> Result<Self, ServerError> {
        let LiveShellSpec {
            server,
            data_dir,
            allowed,
            live,
            vars,
            pane_vars,
            app_dir,
            update_home,
            cli_dir,
        } = spec;
        if let Some(a) = allowed.iter().find(|a| !is_plain_drive_dir(a)) {
            return Err(refused(format!(
                "the lane folder {} is not a plain absolute path",
                a.to_string_lossy()
            )));
        }
        if allowed.is_empty() {
            return Err(refused("a home's server needs the lane's worktree"));
        }
        // A home that isn't a plain drive folder (a UNC profile) only loses the update pane:
        // the lanes still run, and the backend refuses the update with its reason.
        let update_home = update_home.filter(|h| is_plain_drive_dir(h));
        check_pane_vars(&pane_vars)?;
        // The set the backend's launcher vets against too.
        let forbidden = live_agent_forbidden(
            data_dir,
            Some(&server.bin),
            app_dir.as_deref(),
            lookup(vars, "USERPROFILE").map(Path::new),
        );
        let agents = LiveAgents {
            forbidden,
            server_path: lookup(vars, "PATH").map(OsStr::to_os_string),
            update_home,
        };
        let mut home = Self::assemble(server, live, vars, pane_vars, || {
            Ok(HomeScope {
                allowed,
                gate: gate().map_err(refused)?,
                agents,
            })
        })?;
        home.cli_dir = cli_dir.map(|d| (d, lookup(vars, "PATH").map(OsStr::to_os_string)));
        Ok(home)
    }

    /// The home of the server `settings` describe, only to find and stop what runs there
    /// (the installer's and the updater's stop): the same checks as a lane's home, but no
    /// lane, so no pane can be made in it and the live machine is never read.
    pub fn to_stop(
        settings: ServerSettings,
        vars: &[(OsString, OsString)],
    ) -> Result<Self, ServerError> {
        Self::assemble(settings, &[], vars, Vec::new(), || {
            Ok(HomeScope {
                allowed: Vec::new(),
                gate: LiveGate::new(Arc::new(NoLanes)),
                agents: LiveAgents {
                    forbidden: Vec::new(),
                    server_path: None,
                    update_home: None,
                },
            })
        })
    }

    /// The checks and the env of the server `settings` describe. Its `scope` is made last,
    /// once every check has passed.
    fn assemble(
        settings: ServerSettings,
        live: &[PathBuf],
        vars: &[(OsString, OsString)],
        pane_vars: Vec<(String, OsString)>,
        scope: impl FnOnce() -> Result<HomeScope, ServerError>,
    ) -> Result<Self, ServerError> {
        let paths = ServerPaths::new(&settings);
        let ServerSettings {
            bin,
            home,
            life,
            pane_env,
            ..
        } = settings;
        if !is_drive_path(&normalize_path(&home.to_string_lossy())) {
            return Err(refused("the server's home must be an absolute drive path"));
        }
        let root = home
            .parent()
            .ok_or_else(|| refused("the server's home has no folder"))?
            .to_path_buf();
        // A home under %USERPROFILE%\.keitora, \.herdr or %KEITORA_HOME% is refused.
        IsolatedTarget::new(bin.clone(), home.clone(), vars)
            .map_err(|e| refused(format!("{e}")))?;
        let mut forbidden: Vec<PathBuf> = live.to_vec();
        if let Some(profile) = lookup(vars, "USERPROFILE") {
            let profile = PathBuf::from(profile);
            forbidden.push(profile.join(".keitora"));
            forbidden.push(profile.join(".herdr"));
        }
        #[allow(clippy::disallowed_methods)]
        // the live Keitora home this server must stay clear of, from its spawn env
        forbidden.extend(keitora_home(vars));
        if let Some(f) = forbidden.iter().find(|f| overlaps(&home, f)) {
            return Err(refused(format!(
                "the server's home {} overlaps the live home {}",
                home.display(),
                f.display()
            )));
        }
        let bin_dir = bin
            .parent()
            .ok_or_else(|| refused("the bundled binary has no folder"))?;
        if overlaps(&home, bin_dir) {
            return Err(refused(
                "the server's folder and the bundled build's folder overlap",
            ));
        }
        let system_root = lookup(vars, "SystemRoot")
            .ok_or_else(|| refused("SystemRoot is not set: no cmd.exe for the panes"))?;
        let cmd_exe = PathBuf::from(system_root).join("System32").join("cmd.exe");
        let cmd_s = cmd_exe.to_string_lossy();
        if !is_drive_path(&normalize_path(&cmd_s)) || cmd_s.contains('\'') {
            return Err(refused(format!("cmd.exe at {cmd_s} can't be the shell")));
        }

        // Config, state, the config file and the sockets live in the home. Inherited
        // data/cache/runtime dirs under the live Keitora home are dropped.
        #[allow(clippy::disallowed_methods)]
        // the live Keitora home this server must stay clear of, from its spawn env
        let kh = keitora_home(vars).map(|p| p.to_string_lossy().into_owned());
        let mut env = HerdrEnv::base(bin, home.clone(), vars, |v| {
            kh.as_deref()
                .is_some_and(|kh| is_under(&v.to_string_lossy(), kh))
        });
        // Nothing of the starting process's Keitora or git setup reaches the server or its
        // panes (a pane's KEITORA_PANE, a GIT_DIR...).
        for (k, _) in vars {
            let k = k.to_string_lossy();
            if is_scrubbed(&k) && !env.remove.iter().any(|r| r.eq_ignore_ascii_case(&k)) {
                env.remove.push(k.into_owned());
            }
        }
        // Set after the scrub, which drops any carrier the starting process had.
        if let (PaneEnv::Process, Some((name, value))) = (pane_env, PANE_ENV_CARRIER) {
            env.set_var(name, value.into());
        }
        env.set_var("HERDR_CONFIG_PATH", paths.config().into_os_string());
        env.set_var(
            "HERDR_SOCKET_PATH",
            paths.api_socket.clone().into_os_string(),
        );
        hand_user_xdg(&mut env, vars);

        let sockets = SocketPaths {
            client: paths.client_socket.clone(),
            api: paths.api_socket.clone(),
        };
        #[allow(clippy::disallowed_methods)]
        // the live Keitora home this server must stay clear of, from its spawn env
        let live_pipes: Vec<String> = keitora_home(vars)
            .map(|kh| SocketPaths::live(&kh).pipes().to_vec())
            .unwrap_or_default();
        for name in sockets.pipes() {
            if name.len() > PIPE_MAX {
                return Err(refused(format!("the pipe name {name} is too long")));
            }
            if live_pipes.iter().any(|l| same_pipe(l, &name)) {
                return Err(refused(format!("{name} is a live pipe")));
            }
        }
        Ok(Self {
            env,
            paths,
            sockets,
            root,
            cmd_exe,
            scope: scope()?,
            pane_vars,
            cli_dir: None,
            life,
        })
    }

    /// What this home serves.
    #[cfg(test)]
    pub fn scope(&self) -> &HomeScope {
        &self.scope
    }

    /// The server's folder, its home's parent (`<data>\live-herdr` by default).
    pub fn root(&self) -> &Path {
        &self.root
    }

    /// Whether the server ends with this process or outlives it.
    pub fn life(&self) -> ServerLife {
        self.life
    }

    pub fn home(&self) -> &Path {
        &self.env.home
    }

    pub fn bin(&self) -> &Path {
        &self.env.exe
    }

    pub fn sockets(&self) -> &SocketPaths {
        &self.sockets
    }

    pub fn env(&self) -> &HerdrEnv {
        &self.env
    }

    /// The shell every pane runs.
    pub fn cmd_exe(&self) -> &Path {
        &self.cmd_exe
    }

    /// Every variable the server is given on top of what it inherits.
    pub fn server_env(&self) -> &[(String, OsString)] {
        &self.env.set
    }

    /// The server's own process: `<bin> server`. It inherits the app's env (the user's own
    /// `PATH`, profile and system variables, which its panes need) less what it scrubs.
    pub fn server_command(&self) -> Result<Command, ServerError> {
        server_command(&self.env, &[]).map_err(ServerError::Isolation)
    }

    pub fn config_path(&self) -> PathBuf {
        self.paths.config()
    }

    /// The files the fork restores a session from; every start deletes them.
    pub fn session_paths(&self) -> [PathBuf; 3] {
        self.paths.session_files()
    }

    /// Where the server's stdout and stderr go.
    pub fn log_dir(&self) -> PathBuf {
        self.paths.log_dir()
    }

    /// A server CLI call: the argv must be one of [`classify_call`]'s shapes. This is the one
    /// place a call's process is built (the server itself comes from [`server_command`]).
    pub fn command(&self, args: &[String]) -> Result<Command, ServerError> {
        let words: Vec<&str> = args.iter().map(String::as_str).collect();
        classify_call(&words).map_err(from_herdr)?;
        let mut cmd = Command::new(&self.env.exe);
        cmd.args(args);
        self.env.apply(&mut cmd);
        configure_command(&mut cmd);
        Ok(cmd)
    }
}

// ---- allowlist --------------------------------------------------------------

/// One server call, as [`classify_call`] reads an argv.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ServerCall<'a> {
    /// `status server --json`
    Status,
    /// `pane list`
    List,
    /// `agent list`
    Agents,
    /// `pane close <pane>`
    Close { pane: &'a str },
    /// `workspace create --cwd <p> [--env K=V]…`
    Create {
        cwd: &'a str,
        env: Vec<(&'a str, &'a str)>,
    },
    /// `pane run <pane> "<abs>"[ <tail>] & exit`, the tail in its agent's exact grammar
    /// ([`live_tail_ok`])
    Run { pane: &'a str, typed: &'a str },
    /// `pane send-text <pane> <text>`
    SendText { pane: &'a str, text: &'a str },
    /// `pane send-text <pane> <chunk>`: one chunk of a bracketed paste
    /// ([`keitora_terminal::paste::is_paste_chunk`]).
    PasteChunk { pane: &'a str, chunk: &'a str },
    /// `agent prompt <pane> --stdin --require-idle --multiline-needs-bracketed-paste`: a prompt
    /// on stdin into the agent in a pane, all of it checked server-side before anything is
    /// sent.
    AgentPrompt { pane: &'a str },
    /// `pane send-keys <pane> <Enter|Escape|C-c>`
    SendKeys { pane: &'a str, key: &'a str },
    /// `pane read <pane> --source recent --format text --lines <1..=2000>`
    Read { pane: &'a str, lines: u32 },
    /// `pane process-info --pane <pane>`
    ProcessInfo { pane: &'a str },
    /// `server stop`
    Stop,
}

/// An id or path argument: non-empty, no flag, no control character.
fn value(s: &str) -> Option<&str> {
    (!s.is_empty() && !s.starts_with('-') && !s.chars().any(char::is_control)).then_some(s)
}

/// A typed agent run: `"…"` around text with no cmd metacharacter or control character,
/// then the words of a tail its agent's live grammar takes ([`live_tail_ok`]), each after one
/// space, then exactly [`AGENT_EXIT_SUFFIX`].
fn quoted(s: &str) -> Option<&str> {
    let (inner, rest) = s
        .strip_suffix(AGENT_EXIT_SUFFIX)?
        .strip_prefix('"')?
        .split_once('"')?;
    let words: Vec<&str> = match rest.strip_prefix(' ') {
        None if rest.is_empty() => Vec::new(),
        None => return None,
        Some(tail) => tail.split(' ').collect(),
    };
    let tail = live_stem(inner).is_some_and(|stem| live_tail_ok(&stem, &words));
    (tail
        && !inner.is_empty()
        && !inner
            .chars()
            .any(|c| AGENT_METACHARS.contains(&c) || c.is_control()))
    .then_some(s)
}

/// Text `pane send-text` may type: non-empty, at most [`SEND_TEXT_MAX`] bytes, no control
/// character, and no leading `-` (herdr would read it as an option).
fn typed_text(s: &str) -> Option<&str> {
    (!s.is_empty()
        && s.len() <= SEND_TEXT_MAX
        && !s.starts_with('-')
        && !s.chars().any(char::is_control))
    .then_some(s)
}

/// A `pane read --lines` count: digits only, 1 to [`READ_LINES_MAX`].
fn read_lines(s: &str) -> Option<u32> {
    if s.is_empty() || !s.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    s.parse().ok().filter(|n| (1..=READ_LINES_MAX).contains(n))
}

/// The server call an argv is, when it is one of the exact server shapes (a typed agent run
/// in the live grammar).
pub fn classify_call<'a>(args: &[&'a str]) -> Result<ServerCall<'a>, HerdrError> {
    let call = match *args {
        ["status", "server", "--json"] => Some(ServerCall::Status),
        ["pane", "list"] => Some(ServerCall::List),
        ["agent", "list"] => Some(ServerCall::Agents),
        ["server", "stop"] => Some(ServerCall::Stop),
        ["pane", "close", pane] => value(pane).map(|pane| ServerCall::Close { pane }),
        ["pane", "run", pane, typed] => match (value(pane), quoted(typed)) {
            (Some(pane), Some(typed)) => Some(ServerCall::Run { pane, typed }),
            _ => None,
        },
        ["pane", "send-text", pane, text] => match (value(pane), typed_text(text)) {
            (Some(pane), Some(text)) => Some(ServerCall::SendText { pane, text }),
            (Some(pane), None) if keitora_terminal::paste::is_paste_chunk(text) => {
                Some(ServerCall::PasteChunk { pane, chunk: text })
            }
            _ => None,
        },
        ["agent", "prompt", pane, "--stdin", "--require-idle", "--multiline-needs-bracketed-paste"] => {
            value(pane).map(|pane| ServerCall::AgentPrompt { pane })
        }
        ["pane", "send-keys", pane, key] if SEND_KEYS.contains(&key) => {
            value(pane).map(|pane| ServerCall::SendKeys { pane, key })
        }
        ["pane", "read", pane, "--source", "recent", "--format", "text", "--lines", n] => {
            match (value(pane), read_lines(n)) {
                (Some(pane), Some(lines)) => Some(ServerCall::Read { pane, lines }),
                _ => None,
            }
        }
        ["pane", "process-info", "--pane", pane] => {
            value(pane).map(|pane| ServerCall::ProcessInfo { pane })
        }
        ["workspace", "create", "--cwd", cwd, ref rest @ ..] if rest.len() % 2 == 0 => {
            let env: Option<Vec<(&str, &str)>> = rest
                .chunks(2)
                .map(|pair| match *pair {
                    ["--env", kv] => kv
                        .split_once('=')
                        .filter(|(k, v)| !k.is_empty() && !kv.contains('\0') && !v.contains('\0')),
                    _ => None,
                })
                .collect();
            match (value(cwd), env) {
                (Some(cwd), Some(env)) => Some(ServerCall::Create { cwd, env }),
                _ => None,
            }
        }
        _ => None,
    };
    call.ok_or_else(|| HerdrError::Refused(format!("`{}` is not a server call", args.join(" "))))
}

/// Check one pane env against the home: exactly its home's variables, each with its value.
pub fn check_pane_env(
    home: &ServerHome,
    env: &[(String, OsString)],
) -> Result<Vec<(String, String)>, ServerError> {
    let fixed = &home.pane_vars;
    let mut out: Vec<(String, String)> = Vec::new();
    for (k, v) in env {
        let Some((key, want)) = fixed.iter().find(|(f, _)| f.eq_ignore_ascii_case(k)) else {
            return Err(refused(format!("`{k}` is not a pane variable here")));
        };
        if out.iter().any(|(o, _)| o == key) {
            return Err(refused(format!("`{key}` is set twice")));
        }
        if v != want {
            return Err(refused(format!("`{key}` isn't this home's")));
        }
        let v = v
            .to_str()
            .ok_or_else(|| refused(format!("`{key}` has an unusable value")))?;
        out.push((key.clone(), v.to_string()));
    }
    if out.len() != fixed.len() {
        return Err(refused("a pane needs every one of its home's variables"));
    }
    Ok(out)
}

/// The variables a pane may carry: the Keitora pane marker (required), the `keitora` CLI,
/// and the user's Keitora homes; each a plain value.
fn check_pane_vars(vars: &[(String, OsString)]) -> Result<(), ServerError> {
    const ALLOWED: [&str; 4] = [
        "KEITORA_PANE",
        "KEITORA_BIN",
        "KEITORA_HOME",
        "KEITORA_CONFIG_HOME",
    ];
    for (k, v) in vars {
        if !ALLOWED.contains(&k.as_str()) {
            return Err(refused(format!("`{k}` is not a pane variable")));
        }
        let ok = v
            .to_str()
            .is_some_and(|v| !v.is_empty() && !v.contains('\0') && !v.contains('\n'));
        if !ok {
            return Err(refused(format!("`{k}` has an unusable value")));
        }
    }
    if !vars.iter().any(|(k, _)| k == "KEITORA_PANE") {
        return Err(refused("a pane carries the Keitora pane marker"));
    }
    Ok(())
}

// ---- OS seam ----------------------------------------------------------------

// ---- server -----------------------------------------------------------------

/// How [`Server::ensure`] found the server.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Ensured {
    /// A detached server already ran and passed every ownership check.
    Adopted(Started),
    /// This call started it.
    Started(Started),
}

impl Ensured {
    /// What the start or the adoption learned.
    pub fn started(&self) -> &Started {
        match self {
            Ensured::Adopted(s) | Ensured::Started(s) => s,
        }
    }

    pub fn into_started(self) -> Started {
        match self {
            Ensured::Adopted(s) | Ensured::Started(s) => s,
        }
    }
}

/// What a start learned: the server's PID, its creation time and its version.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Started {
    pub pid: u32,
    /// The process's creation time, as a `FILETIME` in 100 ns units.
    pub start_time: u64,
    pub version: Option<String>,
}

/// The log line of a verified start: the server's PID and version, its herdr home (the
/// socket folder's home: `<home>\config\<app>\herdr.sock`) and its API pipe.
pub fn started_log_line(started: &Started, sockets: &SocketPaths) -> String {
    let home = sockets
        .api
        .ancestors()
        .nth(3)
        .unwrap_or(&sockets.api)
        .display();
    format!(
        "managed server started: pid {}, version {}, home {home}, pipe {}",
        started.pid,
        started.version.as_deref().unwrap_or("unknown"),
        crate::server::isolation::pipe_name(&sockets.api),
    )
}

/// What the last stop found once it was done.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Stopped {
    /// The server it stopped.
    pub pid: u32,
    /// The Job held no process any more (a detached server has none: its process ended).
    pub job_empty: bool,
    /// The server's PID no longer runs.
    pub process_gone: bool,
}

/// What [`Server::adopt_panes`] found.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct AdoptReport {
    /// The panes that are this server's again.
    pub adopted: Vec<PaneInfo>,
    /// The saved panes the server no longer has, by pane id.
    pub lost: Vec<String>,
}

/// What [`Server::stop_found`] did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StopFound {
    /// Nothing answered the home's pipes.
    NothingRan,
    /// The home's server ran and was stopped.
    Stopped,
}

/// Where the server is in its life. The lock around it is only ever held to read or
/// change this: never across a CLI call or a wait.
enum Run {
    Idle,
    /// A start is under way; a stop meanwhile cancels it (the start ends what it spawned).
    Starting {
        cancelled: bool,
    },
    Running(Held),
}

/// The server process this one holds: in its kill-on-close Job, or detached on its own (its
/// PID and creation time, which every check compares).
enum Held {
    Job(Box<dyn ServerProcess>),
    /// `adopted`: an earlier run started it and this one adopted it, so the panes that run
    /// recorded may still be on it ([`Server::adopt_panes`]).
    Detached {
        pid: u32,
        start_time: u64,
        adopted: bool,
    },
}

/// The home's server: started, called and stopped only through here.
pub struct Server {
    home: ServerHome,
    ops: Arc<dyn ServerOps>,
    owned: OwnedPanes,
    running: Mutex<Run>,
    last_stop: Mutex<Option<Stopped>>,
    /// What the last live lane's gate found.
    last_exclusive: Mutex<Option<crate::server::gate::LaneFacts>>,
    /// Each live pane's worktree and the agent its `PATH` was built for (`None`: a plain
    /// shell), by pane id: a live run is only ever the agent its pane was made for.
    live_panes: Mutex<HashMap<String, LivePane>>,
}

/// What a live pane was made for.
#[derive(Debug, Clone)]
struct LivePane {
    cwd: PathBuf,
    agent: Option<String>,
}

impl Server {
    pub fn new(home: ServerHome, ops: Arc<dyn ServerOps>) -> Self {
        Self {
            home,
            ops,
            owned: OwnedPanes::new(),
            running: Mutex::new(Run::Idle),
            last_stop: Mutex::new(None),
            last_exclusive: Mutex::new(None),
            live_panes: Mutex::new(HashMap::new()),
        }
    }

    /// Forget every pane: this server's, and what each live one was made for.
    fn forget_panes(&self) {
        self.owned.clear_panes();
        lock(&self.live_panes).clear();
    }

    /// The home's server: [`ServerHome::live_shell`] with its `gate`, served through `ops`.
    pub fn live(
        gate: impl FnOnce() -> Result<LiveGate, String>,
        spec: LiveShellSpec<'_>,
        ops: Arc<dyn ServerOps>,
    ) -> Result<Self, ServerError> {
        Ok(Self::new(ServerHome::live_shell(gate, spec)?, ops))
    }

    /// The live gate's check again, mid-run: still no live pane in or above the lane's
    /// worktree (`cwd`).
    pub fn recheck_exclusive(
        &self,
        cwd: &Path,
    ) -> Result<crate::server::gate::LaneFacts, ServerError> {
        self.home.scope.gate.check(cwd)
    }

    /// What the last live lane's gate found, for the report.
    pub fn last_exclusive(&self) -> Option<crate::server::gate::LaneFacts> {
        lock(&self.last_exclusive).clone()
    }

    pub fn home(&self) -> &ServerHome {
        &self.home
    }

    /// The panes this server created and hasn't closed.
    pub fn owned(&self) -> &OwnedPanes {
        &self.owned
    }

    fn lock(&self) -> MutexGuard<'_, Run> {
        lock(&self.running)
    }

    /// Start the server, or adopt the detached one already running (only with
    /// [`ServerLife::Detached`], and only when it passes every ownership check). Refused
    /// while this one runs or starts, and, with [`ServerLife::KillOnClose`], while anything
    /// answers one of its pipes. The lock is held only to claim the start and to record its
    /// result: the probes, the spawn and the wait for the markers run without it.
    pub fn ensure(&self) -> Result<Ensured, ServerError> {
        {
            let mut run = self.lock();
            let busy = match &mut *run {
                Run::Starting { .. } => true,
                Run::Running(Held::Job(p)) => matches!(p.try_wait(), Ok(None)),
                Run::Running(Held::Detached { pid, .. }) => {
                    self.ops.process(*pid).is_some_and(|f| f.alive)
                }
                Run::Idle => false,
            };
            if busy {
                return Err(ServerError::AlreadyRunning);
            }
            *run = Run::Starting { cancelled: false };
        }
        let result = self.spawn_and_verify();
        let mut run = self.lock();
        let cancelled = matches!(*run, Run::Starting { cancelled: true });
        match result {
            Ok((held, ensured)) if !cancelled => {
                *run = Run::Running(held);
                if let Ensured::Started(started) = &ensured {
                    log::info!(
                        target: "keitora::server",
                        "{}",
                        started_log_line(started, &self.home.sockets)
                    );
                }
                Ok(ensured)
            }
            Ok((held, ensured)) => {
                *run = Run::Idle;
                drop(run);
                // What this call started ends; an adopted server is left as it was.
                if let Ensured::Started(_) = ensured {
                    self.end_started(held);
                }
                Err(ServerError::Down("stopped while starting".into()))
            }
            Err(e) => {
                *run = Run::Idle;
                Err(e)
            }
        }
    }

    /// A start's work, with no lock held: probe (adopting a detached server that answers),
    /// prepare, spawn in the Job or detached, verify.
    fn spawn_and_verify(&self) -> Result<(Held, Ensured), ServerError> {
        self.forget_panes();
        let answers = self
            .home
            .sockets
            .pipes()
            .iter()
            .any(|name| self.ops.pipe_probe(name) != PipeProbe::Absent);
        if answers {
            return match self.home.life {
                ServerLife::KillOnClose => Err(ServerError::AlreadyRunning),
                ServerLife::Detached => {
                    let s = self.adopt()?;
                    let held = Held::Detached {
                        pid: s.pid,
                        start_time: s.start_time,
                        adopted: true,
                    };
                    Ok((held, Ensured::Adopted(s)))
                }
            };
        }
        self.prepare()?;
        let cmd = self.home.server_command()?;
        match self.home.life {
            ServerLife::KillOnClose => {
                let mut process = self
                    .ops
                    .spawn_in_job(cmd, &self.home.log_dir())
                    .map_err(ServerError::Isolation)?;
                match self.verify_start(process.as_mut()) {
                    Ok(started) => Ok((Held::Job(process), Ensured::Started(started))),
                    Err(e) => {
                        // Never leave what this start spawned behind: it is all in the Job.
                        let _ = process.terminate_job();
                        Err(e)
                    }
                }
            }
            ServerLife::Detached => {
                let pid = self
                    .ops
                    .spawn_detached(cmd, &self.home.log_dir())
                    .map_err(ServerError::Isolation)?;
                match self.verify_detached(pid) {
                    Ok(started) => {
                        let held = Held::Detached {
                            pid,
                            start_time: started.start_time,
                            adopted: false,
                        };
                        Ok((held, Ensured::Started(started)))
                    }
                    Err(e) => {
                        // Never leave what this start spawned behind, if it is still ours.
                        if let Some(f) = self.ops.process(pid).filter(|f| self.runs_bin(f)) {
                            self.end_started(Held::Detached {
                                pid,
                                start_time: f.start_time,
                                adopted: false,
                            });
                        }
                        Err(e)
                    }
                }
            }
        }
    }

    /// End a server this process started: its Job, or the detached process once it is
    /// still ours.
    fn end_started(&self, held: Held) {
        match held {
            Held::Job(mut p) => {
                let _ = p.terminate_job();
            }
            Held::Detached {
                pid, start_time, ..
            } => {
                if self.still_ours(pid, start_time) {
                    let _ = self.ops.kill(pid, self.home.bin());
                }
            }
        }
    }

    /// Whether `f` is a live process of the bundled build.
    fn runs_bin(&self, f: &ProcessFacts) -> bool {
        f.alive && normalize_path(&f.image) == normalize_path(&self.home.bin().to_string_lossy())
    }

    /// Whether `pid` still runs the bundled build and was created at `start_time`: checked
    /// again right before every kill, so a reused PID is never ended.
    fn still_ours(&self, pid: u32, start_time: u64) -> bool {
        self.ops
            .process(pid)
            .is_some_and(|f| self.runs_bin(&f) && f.start_time == start_time)
    }

    /// The config, rewritten, and the session files, deleted: nothing is restored.
    fn prepare(&self) -> Result<(), ServerError> {
        let io = |what: &str, e: io::Error| refused(format!("{what}: {e}"));
        self.ops
            .write_file(&self.home.config_path(), &server_config(&self.home.cmd_exe))
            .map_err(|e| io("writing the config", e))?;
        for path in self.home.session_paths() {
            self.ops
                .remove(&path)
                .map_err(|e| io("deleting the session files", e))?;
        }
        // A server that crashed never removed its markers; nothing answers its pipes now, so
        // they are stale, and the start must wait for the child's own.
        for marker in [&self.home.sockets.api, &self.home.sockets.client] {
            self.ops
                .remove(marker)
                .map_err(|e| io("deleting a stale marker", e))?;
        }
        self.ops
            .create_dir_all(&self.home.log_dir())
            .map_err(|e| io("creating the log folder", e))
    }

    /// Both markers name the child; the status runs on our socket, with no detached daemon;
    /// then the ownership check. Gives what the start learned.
    fn verify_start(&self, p: &mut dyn ServerProcess) -> Result<Started, ServerError> {
        let pid = p.pid();
        self.wait_markers(pid, || matches!(p.try_wait(), Ok(None)))?;
        let start_time = self.check_ours(p)?.start_time;
        let version = self.verify_status()?;
        Ok(Started {
            pid,
            start_time,
            version,
        })
    }

    /// [`Self::verify_start`] for a detached child `pid`: no Job, so the ownership check is
    /// its pipe and its image.
    fn verify_detached(&self, pid: u32) -> Result<Started, ServerError> {
        self.wait_markers(pid, || self.ops.process(pid).is_some_and(|f| f.alive))?;
        let start_time = self.check_detached(pid, None)?.start_time;
        let version = self.verify_status()?;
        Ok(Started {
            pid,
            start_time,
            version,
        })
    }

    /// Adopt the detached server answering our pipes: its pipe's PID runs the bundled build,
    /// both markers name that PID and were written after it started, and the status answers
    /// on our socket. Any doubt refuses, and nothing is ended.
    fn adopt(&self) -> Result<Started, ServerError> {
        let api = pipe_name(&self.home.sockets.api);
        let pid = self
            .ops
            .pipe_server_pid(&api)
            .ok_or_else(|| ServerError::NotOurs("the server's pipe has no readable PID".into()))?;
        let facts = self.check_detached(pid, None)?;
        let started = filetime_unix_nanos(facts.start_time);
        for socket in [&self.home.sockets.api, &self.home.sockets.client] {
            let marker = self
                .ops
                .read_file(socket)
                .ok()
                .and_then(|t| parse_marker(&t).ok())
                .ok_or_else(|| {
                    ServerError::NotOurs(format!("no marker at {}", socket.display()))
                })?;
            if marker.pid != pid {
                return Err(ServerError::NotOurs(format!(
                    "a marker names {}, not the pipe's {pid}",
                    marker.pid
                )));
            }
            if marker.nanos < started {
                return Err(ServerError::NotOurs(format!(
                    "{pid} started after its marker was written (a reused PID)"
                )));
            }
        }
        let version = self.verify_status()?;
        Ok(Started {
            pid,
            start_time: facts.start_time,
            version,
        })
    }

    /// Wait until both markers are written, while `alive`; both must name `pid`.
    fn wait_markers(&self, pid: u32, mut alive: impl FnMut() -> bool) -> Result<(), ServerError> {
        let read = |path: &Path| {
            self.ops
                .read_file(path)
                .ok()
                .and_then(|t| parse_marker(&t).ok())
        };
        let mut polls = 0;
        let markers = loop {
            if !alive() {
                return Err(ServerError::Down("the server exited while starting".into()));
            }
            if let (Some(a), Some(c)) = (
                read(&self.home.sockets.api),
                read(&self.home.sockets.client),
            ) {
                break [a, c];
            }
            polls += 1;
            if polls >= START_POLLS {
                return Err(ServerError::Down(
                    "the server wrote no markers in time".into(),
                ));
            }
            self.ops.sleep(POLL);
        };
        if let Some(m) = markers.iter().find(|m| m.pid != pid) {
            return Err(ServerError::NotOurs(format!(
                "a marker names {}, not the child {pid}",
                m.pid
            )));
        }
        Ok(())
    }

    /// The status runs on our socket and says running; a kill-on-close server's, also with
    /// no detached daemon, since one in its Job that says so handed off to a process outside
    /// it. herdr calls any server with no console outside a kill-on-close Job a detached
    /// daemon, which is what a detached start makes (and what it adopts), so there the PID
    /// checks alone tie the pipe to the process. Gives its version.
    fn verify_status(&self) -> Result<Option<String>, ServerError> {
        let in_job = self.home.life == ServerLife::KillOnClose;
        let facts = parse_status(&self.run_json(&["status", "server", "--json"], STATUS_DEADLINE)?);
        let want = normalize_path(&self.home.sockets.api.to_string_lossy());
        if facts.socket.as_deref().map(normalize_path) != Some(want) {
            return Err(ServerError::NotOurs(format!(
                "the status answers for {:?}",
                facts.socket
            )));
        }
        if !facts.running {
            return Err(ServerError::Down("the status says not running".into()));
        }
        if in_job && facts.detached_daemon != Some(false) {
            return Err(ServerError::NotOurs(format!(
                "detached_server_daemon is {:?}",
                facts.detached_daemon
            )));
        }
        Ok(facts.version)
    }

    /// The ownership check of a detached server `pid`: it runs, serves the server's pipe,
    /// runs the bundled build, and (once recorded) was created at `start_time`. Any doubt
    /// refuses. Gives the process's facts.
    fn check_detached(
        &self,
        pid: u32,
        start_time: Option<u64>,
    ) -> Result<ProcessFacts, ServerError> {
        let facts = match self.ops.process(pid) {
            Some(f) if f.alive => f,
            _ => return Err(ServerError::Down(format!("{pid} no longer runs"))),
        };
        if !self.runs_bin(&facts) {
            return Err(ServerError::NotOurs(format!(
                "{pid} runs {}, not the bundled build",
                facts.image
            )));
        }
        if start_time.is_some_and(|t| t != facts.start_time) {
            return Err(ServerError::NotOurs(format!(
                "{pid} is another process now (a reused PID)"
            )));
        }
        let api = pipe_name(&self.home.sockets.api);
        match self.ops.pipe_server_pid(&api) {
            Some(s) if s == pid => Ok(facts),
            other => Err(ServerError::NotOurs(format!(
                "the server's pipe is served by {other:?}, not {pid}"
            ))),
        }
    }

    /// The ownership check: the child runs, serves the server's pipe, is in its Job, and runs
    /// the bundled build. Any doubt refuses. Gives the process's facts.
    fn check_ours(&self, p: &mut dyn ServerProcess) -> Result<ProcessFacts, ServerError> {
        let pid = p.pid();
        match p.try_wait() {
            Ok(None) => {}
            Ok(Some(code)) => return Err(ServerError::Down(format!("it exited ({code})"))),
            Err(e) => return Err(ServerError::NotOurs(format!("its state is unknown: {e}"))),
        }
        let api = pipe_name(&self.home.sockets.api);
        match self.ops.pipe_server_pid(&api) {
            Some(s) if s == pid => {}
            other => {
                return Err(ServerError::NotOurs(format!(
                    "the server's pipe is served by {other:?}, not {pid}"
                )))
            }
        }
        match p.job_pids() {
            Ok(pids) if pids.contains(&pid) => {}
            Ok(_) => return Err(ServerError::NotOurs(format!("{pid} is not in its Job"))),
            Err(e) => return Err(ServerError::NotOurs(format!("the Job can't be read: {e}"))),
        }
        let bin = normalize_path(&self.home.bin().to_string_lossy());
        match self.ops.process(pid) {
            Some(f) if f.alive && normalize_path(&f.image) == bin => Ok(f),
            Some(f) => Err(ServerError::NotOurs(format!(
                "{pid} runs {}, not the bundled build",
                f.image
            ))),
            None => Err(ServerError::NotOurs(format!("{pid} can't be read"))),
        }
    }

    /// The ownership check on the running server, under the lock (process facts only);
    /// the lock is released before the caller runs anything.
    fn checked(&self) -> Result<(), ServerError> {
        match &mut *self.lock() {
            Run::Running(Held::Job(p)) => self.check_ours(p.as_mut()).map(|_| ()),
            Run::Running(Held::Detached {
                pid, start_time, ..
            }) => self.check_detached(*pid, Some(*start_time)).map(|_| ()),
            Run::Starting { .. } => Err(ServerError::Down("it is still starting".into())),
            Run::Idle => Err(ServerError::Down("it was never started".into())),
        }
    }

    /// One CLI call: the shape is checked, then the ownership check runs, then the call
    /// (with the lock released).
    fn call(&self, args: &[&str], deadline: Duration) -> Result<RawOutput, ServerError> {
        self.call_labeled(args, &args.join(" "), deadline)
    }

    /// [`Self::call`] logged and reported as `label`.
    fn call_labeled(
        &self,
        args: &[&str],
        label: &str,
        deadline: Duration,
    ) -> Result<RawOutput, ServerError> {
        let args: Vec<String> = args.iter().map(|s| s.to_string()).collect();
        let cmd = self.home.command(&args)?;
        self.checked()?;
        self.ops
            .run(cmd, label, deadline)
            .map_err(ServerError::Herdr)
    }

    /// A JSON call made during a start: the process isn't recorded as running yet, and the
    /// ownership check already passed.
    fn run_json(&self, args: &[&str], deadline: Duration) -> Result<Value, ServerError> {
        let args: Vec<String> = args.iter().map(|s| s.to_string()).collect();
        let cmd = self.home.command(&args)?;
        let out = self
            .ops
            .run(cmd, &args.join(" "), deadline)
            .map_err(ServerError::Herdr)?;
        interpret_json(&out).map_err(ServerError::Herdr)
    }

    /// Stop the server: `server stop` once the ownership check passes, then the Job is
    /// terminated. Nothing to do when none was started; a start under way is cancelled (it
    /// ends what it spawned). What answers the pipe when it isn't ours is left alone
    /// ([`ServerError::NotOurs`]); this server's own Job still ends. A detached server is
    /// checked again right before it is ended, and a PID that is no longer ours is never
    /// ended. The process is taken out under the lock and everything after runs without it.
    pub fn stop(&self) -> Result<(), ServerError> {
        let held = {
            let mut run = self.lock();
            match std::mem::replace(&mut *run, Run::Idle) {
                Run::Running(h) => h,
                Run::Starting { .. } => {
                    *run = Run::Starting { cancelled: true };
                    return Ok(());
                }
                Run::Idle => return Ok(()),
            }
        };
        match held {
            Held::Job(process) => self.stop_job(process),
            Held::Detached {
                pid, start_time, ..
            } => self.stop_detached(pid, start_time),
        }
    }

    /// Stop the home's server whoever started it (the installer's and the updater's stop):
    /// the one this process runs, else a detached one that answers the home's pipes and
    /// passes every ownership check of an adoption, which is then stopped as one this
    /// process holds ([`Server::stop`]). Nothing answering is nothing to stop; something
    /// answering that isn't ours is refused and left alone ([`ServerError::NotOurs`]).
    pub fn stop_found(&self) -> Result<StopFound, ServerError> {
        if !matches!(*self.lock(), Run::Idle) {
            return self.stop().map(|()| StopFound::Stopped);
        }
        let answers = self
            .home
            .sockets
            .pipes()
            .iter()
            .any(|name| self.ops.pipe_probe(name) != PipeProbe::Absent);
        if !answers {
            return Ok(StopFound::NothingRan);
        }
        let s = self.adopt()?;
        self.stop_detached(s.pid, s.start_time)
            .map(|()| StopFound::Stopped)
    }

    fn stop_job(&self, mut process: Box<dyn ServerProcess>) -> Result<(), ServerError> {
        let pid = process.pid();
        let checked = self.check_ours(process.as_mut());
        if checked.is_ok() {
            if let Ok(cmd) = self.home.command(&["server".into(), "stop".into()]) {
                let _ = self.ops.run(cmd, "server stop", STOP_DEADLINE);
            }
        }
        let terminated = process.terminate_job();
        let mut empty = false;
        for _ in 0..STOP_POLLS {
            if matches!(process.job_pids(), Ok(p) if p.is_empty()) {
                empty = true;
                break;
            }
            self.ops.sleep(POLL);
        }
        self.forget_panes();
        let gone = self.ops.process(pid).is_none_or(|f| !f.alive);
        *lock(&self.last_stop) = Some(Stopped {
            pid,
            job_empty: empty,
            process_gone: gone,
        });
        if let Err(ServerError::NotOurs(m)) = checked {
            return Err(ServerError::NotOurs(m));
        }
        terminated.map_err(|e| ServerError::Down(format!("terminating the Job: {e}")))?;
        if !empty {
            return Err(ServerError::Down("the Job still holds processes".into()));
        }
        Ok(())
    }

    /// A detached server's stop: no Job to end, so `server stop`, a wait, and an end of the
    /// process only while it is still ours.
    fn stop_detached(&self, pid: u32, start_time: u64) -> Result<(), ServerError> {
        self.forget_panes();
        let record = |gone: bool| {
            *lock(&self.last_stop) = Some(Stopped {
                pid,
                job_empty: gone,
                process_gone: gone,
            });
        };
        match self.check_detached(pid, Some(start_time)) {
            Ok(_) => {}
            // It already ended: nothing to stop.
            Err(ServerError::Down(_)) => {
                record(true);
                return Ok(());
            }
            Err(e) => {
                record(!self.still_ours(pid, start_time));
                return Err(e);
            }
        }
        if let Ok(cmd) = self.home.command(&["server".into(), "stop".into()]) {
            let _ = self.ops.run(cmd, "server stop", STOP_DEADLINE);
        }
        for _ in 0..STOP_POLLS {
            if !self.still_ours(pid, start_time) {
                record(true);
                return Ok(());
            }
            self.ops.sleep(POLL);
        }
        // Checked again right before the end: a reused PID is never ended.
        if self.still_ours(pid, start_time) {
            if let Err(e) = self.ops.kill(pid, self.home.bin()) {
                record(false);
                return Err(ServerError::Down(format!("ending {pid}: {e}")));
            }
        }
        let gone = !self.still_ours(pid, start_time);
        record(gone);
        if !gone {
            return Err(ServerError::Down(format!("{pid} still runs")));
        }
        Ok(())
    }

    /// What the last stop found, once one ran.
    pub fn last_stop(&self) -> Option<Stopped> {
        *lock(&self.last_stop)
    }

    /// `status server --json`, from our server only.
    pub fn status(&self) -> Result<ServerStatus, ServerError> {
        let out = self.call(&["status", "server", "--json"], STATUS_DEADLINE)?;
        let v = interpret_json(&out).map_err(ServerError::Herdr)?;
        Ok(ServerStatus {
            running: v.get("running").and_then(Value::as_bool).unwrap_or(false),
            version: v.get("version").and_then(Value::as_str).map(str::to_string),
            protocol: v.get("protocol").and_then(Value::as_u64),
            socket: v.get("socket").and_then(Value::as_str).map(str::to_string),
        })
    }

    /// The agents herdr reports on this server's panes that this process created (`agent
    /// list`): each with its status and state seqs, for turn tracking.
    pub fn agents(&self) -> Result<Vec<keitora_core::herdr_agents::AgentInfo>, ServerError> {
        let out = self.call(&["agent", "list"], QUICK_DEADLINE)?;
        let v = interpret_json(&out).map_err(ServerError::Herdr)?;
        if v.pointer("/result/agents")
            .and_then(Value::as_array)
            .is_none()
        {
            return Err(ServerError::Herdr(HerdrError::Parse(
                "agent list: no agents".into(),
            )));
        }
        Ok(keitora_core::herdr_agents::parse_agent_list(&v)
            .into_iter()
            .filter(|a| self.owned.owns_pane(&a.pane_id))
            .collect())
    }

    /// This server's panes that this process created.
    pub fn list(&self) -> Result<Vec<PaneInfo>, ServerError> {
        let out = self.call(&["pane", "list"], QUICK_DEADLINE)?;
        let v = interpret_json(&out).map_err(ServerError::Herdr)?;
        let panes = v
            .pointer("/result/panes")
            .and_then(Value::as_array)
            .ok_or_else(|| ServerError::Herdr(HerdrError::Parse("pane list: no panes".into())))?;
        Ok(panes
            .iter()
            .filter_map(parse_pane)
            .filter(|p| self.owned.owns_pane(&p.pane_id))
            .collect())
    }

    /// Take back the panes an earlier run of the app made on this server, which it adopted
    /// ([`Ensured::Adopted`]): each saved `(pane id, terminal id)` the server still lists
    /// under both ids is this server's again. A pane the server lists but `saved` doesn't
    /// name is not ours and stays foreign; a saved one it no longer lists (or lists under
    /// another terminal) is lost. Refused on a server this run started: its panes are new.
    pub fn adopt_panes(&self, saved: &[(&str, &str)]) -> Result<AdoptReport, ServerError> {
        let adopted = matches!(
            &*self.lock(),
            Run::Running(Held::Detached { adopted: true, .. })
        );
        if !adopted {
            return Err(refused(
                "only a server this run adopted has panes to take back",
            ));
        }
        let out = self.call(&["pane", "list"], QUICK_DEADLINE)?;
        let v = interpret_json(&out).map_err(ServerError::Herdr)?;
        let listed: Vec<PaneInfo> = v
            .pointer("/result/panes")
            .and_then(Value::as_array)
            .ok_or_else(|| ServerError::Herdr(HerdrError::Parse("pane list: no panes".into())))?
            .iter()
            .filter_map(parse_pane)
            .collect();
        let mut report = AdoptReport::default();
        for (pane_id, terminal_id) in saved {
            match listed
                .iter()
                .find(|p| p.pane_id == *pane_id && p.terminal_id == *terminal_id)
            {
                Some(p) => {
                    self.owned.admit_pair(&p.pane_id, &p.terminal_id);
                    report.adopted.push(p.clone());
                }
                None => report.lost.push(pane_id.to_string()),
            }
        }
        Ok(report)
    }

    /// A new workspace in `cwd` (one of the lanes' worktrees, with no `.` or `..` part), its
    /// root pane carrying `env` (checked by [`check_pane_env`]), for the agent at `agent`
    /// (`None`: a plain shell).
    ///
    /// - A vetted `agent` ([`check_live_agent_path`]) puts its folder first on the pane's
    ///   `PATH`, before the server's own ([`agent_pane_path`]); the caller's `env` never sets
    ///   `PATH`.
    /// - With a managed CLI folder ([`CliDir`]), that folder goes first on every pane's
    ///   `PATH` (a plain shell's too), ahead of an agent's folder.
    ///
    /// A plain shell (no `agent`) may also open in the user's home the spec named: an agent
    /// CLI's update pane. Its env is checked as a lane's, [`NO_CWD_EXE`] is added to it, and
    /// the live gate is passed for that folder.
    pub fn create(
        &self,
        cwd: &Path,
        env: &[(String, OsString)],
        agent: Option<&Path>,
    ) -> Result<PaneInfo, ServerError> {
        let cwd_s = cwd
            .to_str()
            .ok_or_else(|| refused("the cwd is not UTF-8"))?;
        if has_relative_part(cwd_s) {
            return Err(refused(format!("the cwd {cwd_s} has a relative part")));
        }
        let scope = &self.home.scope;
        let here = normalize_path(cwd_s);
        let same = |p: &Path| normalize_path(&p.to_string_lossy()) == here;
        let mut update_pane = false;
        if !scope.allowed.iter().any(|a| same(a)) {
            let home = scope.agents.update_home.as_deref();
            if agent.is_some() || !home.is_some_and(same) {
                return Err(refused(format!("{cwd_s} is not the lane's worktree")));
            }
            update_pane = true;
        }
        // Everything this process can check alone first: the live herdr is read only for a
        // create that can otherwise go ahead.
        let mut env = check_pane_env(&self.home, env)?;
        if update_pane {
            env.push((NO_CWD_EXE.0.into(), NO_CWD_EXE.1.into()));
        }
        let live_agent = match agent {
            None => None,
            Some(exe) => {
                let path = check_live_agent_path(&scope.agents, exe)?.path;
                let dir = Path::new(path)
                    .parent()
                    .and_then(Path::to_str)
                    .ok_or_else(|| refused(format!("the agent {path} has no folder")))?;
                Some((
                    path.to_string(),
                    dir.to_string(),
                    scope.agents.server_path.clone(),
                ))
            }
        };
        let facts = scope.gate.check(cwd)?;
        *lock(&self.last_exclusive) = Some(facts);
        // Past every check: the managed CLI's folder first on a real-projects pane's `PATH`
        // (an agent's folder next), then the server's own. Without it a plain shell keeps the
        // server's `PATH`.
        let cli = self
            .home
            .cli_dir
            .as_ref()
            .and_then(|(d, p)| Some((d.get()?, p)));
        let live_agent = match (live_agent, cli) {
            (Some((path, dir, server_path)), cli) => {
                let front: Vec<&str> = cli
                    .map(|(c, _)| c)
                    .into_iter()
                    .chain([dir.as_str()])
                    .collect();
                env.push((
                    "PATH".into(),
                    pane_path_front(&front, server_path.as_deref()),
                ));
                Some(path)
            }
            (None, Some((c, server_path))) => {
                env.push(("PATH".into(), pane_path_front(&[c], server_path.as_deref())));
                None
            }
            (None, None) => None,
        };
        let pairs: Vec<String> = env.iter().map(|(k, v)| format!("{k}={v}")).collect();
        let mut args: Vec<&str> = vec!["workspace", "create", "--cwd", cwd_s];
        for kv in &pairs {
            args.extend(["--env", kv.as_str()]);
        }
        let out = self.call(&args, CREATE_DEADLINE)?;
        let v = interpret_json(&out).map_err(ServerError::Herdr)?;
        let pane = v
            .pointer("/result/root_pane")
            .and_then(parse_pane)
            .ok_or_else(|| {
                ServerError::Herdr(HerdrError::Parse("workspace create: no root_pane".into()))
            })?;
        self.owned.admit_pair(&pane.pane_id, &pane.terminal_id);
        lock(&self.live_panes).insert(
            pane.pane_id.clone(),
            LivePane {
                cwd: cwd.to_path_buf(),
                agent: live_agent,
            },
        );
        Ok(pane)
    }

    /// Type the agent at `exe` (quoted), then the words of `tail`, then ` & exit`, into a
    /// pane this server made: the pane ends when the agent does. `exe` passes
    /// [`check_live_agent_path`] and is the agent the pane was made for, `tail` is one the
    /// live grammar takes ([`live_tail_ok`]), and the live gate is checked again for the
    /// pane's worktree just before the line is typed.
    pub fn run_agent(&self, pane_id: &str, exe: &Path, tail: &[&str]) -> Result<(), ServerError> {
        let LiveAgentPath { path, stem } = check_live_agent_path(&self.home.scope.agents, exe)?;
        if !live_tail_ok(&stem, tail) {
            return Err(refused(format!(
                "`{}` is not a tail {stem} takes",
                tail.join(" ")
            )));
        }
        let mut typed = format!("\"{path}\"");
        for word in tail {
            typed.push(' ');
            typed.push_str(word);
        }
        typed.push_str(AGENT_EXIT_SUFFIX);
        self.owns(pane_id)?;
        let made = lock(&self.live_panes).get(pane_id).cloned();
        let Some(made) = made else {
            return Err(refused(format!("pane `{pane_id}` is not a lane's")));
        };
        let same = made
            .agent
            .as_deref()
            .is_some_and(|a| normalize_path(a) == normalize_path(path));
        if !same {
            return Err(refused(format!(
                "pane `{pane_id}` was not made for the agent {path}"
            )));
        }
        // The gate again: a live pane may have opened in the worktree since the create.
        let facts = self.home.scope.gate.check(&made.cwd)?;
        *lock(&self.last_exclusive) = Some(facts);
        let out = self.call(&["pane", "run", pane_id, &typed], QUICK_DEADLINE)?;
        interpret_json(&out).map_err(ServerError::Herdr)?;
        Ok(())
    }

    /// Refused unless this server made `pane_id` and hasn't closed it.
    fn owns(&self, pane_id: &str) -> Result<(), ServerError> {
        if self.owned.owns_pane(pane_id) {
            Ok(())
        } else {
            Err(refused(format!("pane `{pane_id}` is not ours")))
        }
    }

    /// Type `text` (no control character, no leading `-`, at most [`SEND_TEXT_MAX`] bytes)
    /// into a pane this server made, with no Enter.
    pub fn send_text(&self, pane_id: &str, text: &str) -> Result<(), ServerError> {
        self.owns(pane_id)?;
        // Checked here too: the allowlist also passes a paste chunk under this argv shape.
        if typed_text(text).is_none() {
            return Err(refused("the text can't be typed as one line"));
        }
        let out = self.call(&["pane", "send-text", pane_id, text], QUICK_DEADLINE)?;
        interpret_json(&out).map_err(ServerError::Herdr)?;
        Ok(())
    }

    /// Type one chunk of a bracketed paste ([`keitora_terminal::paste::paste_chunks`]) into a pane this
    /// server made. The call's label names the pane and the chunk's size, never its text.
    pub fn paste_chunk(&self, pane_id: &str, chunk: &str) -> Result<(), ServerError> {
        self.owns(pane_id)?;
        let label = format!(
            "pane send-text {pane_id} <paste chunk, {} bytes>",
            chunk.len()
        );
        let out = self.call_labeled(
            &["pane", "send-text", pane_id, chunk],
            &label,
            QUICK_DEADLINE,
        )?;
        interpret_json(&out).map_err(ServerError::Herdr)?;
        Ok(())
    }

    /// Prompt the agent in a pane this server made with `text` (no control character but
    /// `\n`, at most [`keitora_terminal::paste::PASTE_TEXT_MAX`] bytes), through the server's own agent
    /// prompt: refused unless the agent is idle and the pane's foreground program, bracketed
    /// as the agent asked for, a multi-line prompt refused while bracketed paste is off,
    /// then Enter. The text goes on the call's stdin, never its command line, and its label
    /// names the pane and the size only.
    pub fn agent_prompt(&self, pane_id: &str, text: &str) -> Result<(), ServerError> {
        self.owns(pane_id)?;
        if text.trim().is_empty()
            || text.len() > keitora_terminal::paste::PASTE_TEXT_MAX
            || text.chars().any(|c| c != '\n' && c.is_control())
        {
            return Err(refused("the prompt can't be sent to an agent"));
        }
        let args = [
            "agent",
            "prompt",
            pane_id,
            "--stdin",
            "--require-idle",
            "--multiline-needs-bracketed-paste",
        ];
        let label = format!("agent prompt {pane_id} <{} bytes>", text.len());
        let args: Vec<String> = args.iter().map(|s| s.to_string()).collect();
        let cmd = self.home.command(&args)?;
        self.checked()?;
        let out = self
            .ops
            .run_with_input(cmd, &label, PROMPT_DEADLINE, text.as_bytes())
            .map_err(ServerError::Herdr)?;
        interpret_json(&out).map_err(ServerError::Herdr)?;
        Ok(())
    }

    /// Press one of [`SEND_KEYS`] in a pane this server made.
    pub fn send_keys(&self, pane_id: &str, key: &str) -> Result<(), ServerError> {
        self.owns(pane_id)?;
        let out = self.call(&["pane", "send-keys", pane_id, key], QUICK_DEADLINE)?;
        interpret_json(&out).map_err(ServerError::Herdr)?;
        Ok(())
    }

    /// The last `lines` (1 to [`READ_LINES_MAX`]) of a pane this server made, as plain text.
    pub fn read(&self, pane_id: &str, lines: u32) -> Result<String, ServerError> {
        self.owns(pane_id)?;
        let n = lines.to_string();
        let args = [
            "pane", "read", pane_id, "--source", "recent", "--format", "text", "--lines", &n,
        ];
        let out = self.call(&args, QUICK_DEADLINE)?;
        interpret_raw(out).map_err(ServerError::Herdr)
    }

    /// The shell pid and foreground pids of a pane this server made.
    pub fn process_info(&self, pane_id: &str) -> Result<PaneProcessInfo, ServerError> {
        self.owns(pane_id)?;
        let out = self.call(&["pane", "process-info", "--pane", pane_id], QUICK_DEADLINE)?;
        let v = interpret_json(&out).map_err(ServerError::Herdr)?;
        parse_process_info(&v).ok_or_else(|| {
            ServerError::Herdr(HerdrError::Parse(
                "pane process-info: no process_info".into(),
            ))
        })
    }

    /// The image of a running process, as the OS reports it; `None` when it isn't running
    /// or can't be read.
    pub fn process_image(&self, pid: u32) -> Option<String> {
        self.ops.process(pid).filter(|f| f.alive).map(|f| f.image)
    }

    /// Close a pane this server made; one already gone counts as closed.
    pub fn close(&self, pane_id: &str) -> Result<(), ServerError> {
        self.owns(pane_id)?;
        let out = self.call(&["pane", "close", pane_id], QUICK_DEADLINE)?;
        match interpret_json(&out) {
            Ok(_) => {}
            Err(e) if e.api_code() == Some("pane_not_found") => {}
            Err(e) => return Err(ServerError::Herdr(e)),
        }
        self.owned.release(pane_id);
        lock(&self.live_panes).remove(pane_id);
        Ok(())
    }

    /// Where this server's panes get their byte streams: its client pipe, behind the
    /// owned-pane check, so a stream opens only to a terminal this server created.
    pub fn stream_port(&self) -> Arc<dyn StreamPort> {
        let pipe = PipePort::new(self.home.sockets.client.clone());
        Arc::new(OwnedPort::new(Arc::new(pipe), self.owned.clone()))
    }

    /// One message once the running server's process exits (its code, if known), from a
    /// thread blocked on the process: no polling. Refused when none runs.
    pub fn exit_signal(&self) -> Result<async_channel::Receiver<Option<i32>>, ServerError> {
        let wait = match &*self.lock() {
            Run::Running(Held::Job(p)) => p
                .exit_waiter()
                .map_err(|e| ServerError::Down(format!("no wait on its process: {e}")))?,
            Run::Running(Held::Detached { pid, .. }) => self
                .ops
                .exit_waiter(*pid)
                .map_err(|e| ServerError::Down(format!("no wait on its process: {e}")))?,
            _ => return Err(ServerError::Down("it was never started".into())),
        };
        let (tx, rx) = async_channel::bounded(1);
        std::thread::Builder::new()
            .name("home-server-watch".into())
            .spawn(move || {
                let _ = tx.try_send(wait());
            })
            .map_err(|e| ServerError::Down(format!("no watch on its process: {e}")))?;
        Ok(rx)
    }
}

/// What `pane process-info` reports for one pane: its shell and its foreground processes.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PaneProcessInfo {
    pub shell_pid: Option<u32>,
    /// The foreground processes' pids, in herdr's order.
    pub pids: Vec<u32>,
}

/// `pane process-info`'s answer (`/result/process_info`): `None` when it has no such object.
/// A missing or unreadable `foreground_processes` is an empty list.
pub fn parse_process_info(v: &Value) -> Option<PaneProcessInfo> {
    let info = v.pointer("/result/process_info")?.as_object()?;
    let pid = |v: &Value| v.as_u64().and_then(|n| u32::try_from(n).ok());
    Some(PaneProcessInfo {
        shell_pid: info.get("shell_pid").and_then(pid),
        pids: info
            .get("foreground_processes")
            .and_then(Value::as_array)
            .map(|ps| {
                ps.iter()
                    .filter_map(|p| p.get("pid").and_then(pid))
                    .collect()
            })
            .unwrap_or_default(),
    })
}

#[cfg(windows)]
pub use real::RealServerOps;

#[cfg(windows)]
mod real {
    use super::*;
    use crate::server::herdr::run_bounded;
    use crate::server::isolation::{pipe_server_pid, ExitWaiter, IsolationOs, RealOs};

    /// The Windows server ops: the isolated protocol's OS calls.
    pub struct RealServerOps;

    impl ServerOps for RealServerOps {
        fn pipe_probe(&self, name: &str) -> PipeProbe {
            RealOs.pipe_probe(name)
        }

        fn pipe_server_pid(&self, name: &str) -> Option<u32> {
            pipe_server_pid(name)
        }

        fn process(&self, pid: u32) -> Option<ProcessFacts> {
            RealOs.process(pid)
        }

        fn read_file(&self, path: &Path) -> io::Result<String> {
            RealOs.read_file(path)
        }

        fn write_file(&self, path: &Path, text: &str) -> io::Result<()> {
            RealOs.write_file(path, text)
        }

        fn create_dir_all(&self, path: &Path) -> io::Result<()> {
            RealOs.create_dir_all(path)
        }

        fn remove(&self, path: &Path) -> io::Result<()> {
            let gone = |r: io::Result<()>| match r {
                Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
                r => r,
            };
            match std::fs::symlink_metadata(path) {
                Err(e) => gone(Err(e)),
                // A link is removed, never followed.
                Ok(md) if md.file_type().is_symlink() => {
                    gone(std::fs::remove_dir(path).or_else(|_| std::fs::remove_file(path)))
                }
                Ok(md) if md.is_dir() => gone(std::fs::remove_dir_all(path)),
                Ok(_) => gone(std::fs::remove_file(path)),
            }
        }

        fn spawn_in_job(
            &self,
            cmd: Command,
            log_dir: &Path,
        ) -> Result<Box<dyn ServerProcess>, IsolationError> {
            RealOs.spawn_in_job(cmd, log_dir)
        }

        fn spawn_detached(&self, mut cmd: Command, log_dir: &Path) -> Result<u32, IsolationError> {
            use std::os::windows::process::CommandExt;
            const DETACHED_PROCESS: u32 = 0x0000_0008;
            const CREATE_NEW_PROCESS_GROUP: u32 = 0x0000_0200;
            const CREATE_BREAKAWAY_FROM_JOB: u32 = 0x0100_0000;
            let file = |name: &str| {
                std::fs::File::create(log_dir.join(name))
                    .map_err(|e| IsolationError::Spawn(e.to_string()))
            };
            cmd.stdin(std::process::Stdio::null())
                .stdout(file("server-stdout.log")?)
                .stderr(file("server-stderr.log")?);
            let base = DETACHED_PROCESS | CREATE_NEW_PROCESS_GROUP;
            cmd.creation_flags(base | CREATE_BREAKAWAY_FROM_JOB);
            match cmd.spawn() {
                Ok(c) => Ok(c.id()),
                // A job that forbids breaking away: start inside it.
                Err(_) => {
                    cmd.creation_flags(base);
                    cmd.spawn()
                        .map(|c| c.id())
                        .map_err(|e| IsolationError::Spawn(format!("start: {e}")))
                }
            }
        }

        fn kill(&self, pid: u32, image: &Path) -> io::Result<()> {
            RealOs.kill_pid(pid, &normalize_path(&image.to_string_lossy()))
        }

        fn exit_waiter(&self, pid: u32) -> io::Result<ExitWaiter> {
            crate::server::isolation::process_exit_waiter(pid)
                .ok_or_else(|| io::Error::other(format!("{pid} can't be waited on")))
        }

        fn run(
            &self,
            cmd: Command,
            label: &str,
            deadline: Duration,
        ) -> Result<RawOutput, HerdrError> {
            run_bounded(cmd, label, deadline)
        }

        fn run_with_input(
            &self,
            cmd: Command,
            label: &str,
            deadline: Duration,
            input: &[u8],
        ) -> Result<RawOutput, HerdrError> {
            crate::server::herdr::run_bounded_with_input(cmd, label, deadline, Some(input))
        }

        fn sleep(&self, d: Duration) {
            std::thread::sleep(d);
        }
    }
}

// The fixtures are Windows paths, so the tests run on Windows only.
#[cfg(all(test, windows))]
pub(crate) mod tests;
