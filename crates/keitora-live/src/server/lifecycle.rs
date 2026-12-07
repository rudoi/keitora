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
use std::time::Instant;

use keitora_core::herdr_build::{self, BuildId};
use keitora_core::locks::lock;
use std::time::Duration;

use keitora_term::stream::{PipePort, StreamPort};
use serde_json::Value;

use crate::login_env::LoginPath;
pub use crate::server::agent::{
    agent_pane_path, check_live_agent_path, is_plain_drive_dir, live_agent_forbidden, live_tail_ok,
    pane_path_front, resume_id, vet_live_agent, CliDir, Flavor, LiveAgentPath, LiveAgents,
    AGENT_EXIT_SUFFIX, AGENT_METACHARS, LIVE_AGENT_STEMS, RESUME_ID_MAX,
};
use crate::server::agent::{has_relative_part, says_utf8};
use crate::server::herdr::{
    configure_command, interpret_json, interpret_raw, is_under, keitora_home, lookup,
    normalize_path, parse_pane, HerdrEnv, HerdrError, PaneInfo, RawOutput, ServerStatus,
    CREATE_DEADLINE, QUICK_DEADLINE, STATUS_DEADLINE,
};
use crate::server::isolation::filetime_unix_nanos;
use crate::server::isolation::{
    parse_marker, parse_status, server_command, EndpointProbe, IsolatedTarget, IsolationError,
    ProcessFacts, ProcessId, ServerProcess, SocketPaths,
};
use crate::server::launch_record::{self, Launch, LaunchRecord};
use crate::server::ops::ServerOps;
use crate::server::owned::OwnedPanes;
use crate::server::paths::ServerPaths;
pub use crate::server::platform::windows_rules::{server_config, PIPE_MAX};
use crate::server::platform::{OwnershipProof, PlatformRules};
use crate::server::scratch_source::OwnedPort;
use crate::server::settings::{PaneEnv, ServerLife, ServerSettings};
use crate::server::start_record::{self, Record};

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
/// How many polls a start waits for the server to be ready (15 s).
const START_POLLS: u32 = 150;
/// How long a start waits for the server to be ready, whatever each poll takes.
const START_LIMIT: Duration = Duration::from_secs(15);
/// What a Mac server is told, to run in the user's own session rather than the app's.
const MAC_CONTEXT: (&str, &str) = ("HERDR_MACOS_SERVER_CONTEXT", "user");
/// The shell of a home built only to stop its server, when the environment names none.
const STOP_SHELL: &str = "/bin/zsh";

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
/// spelled with an 8.3 short name, a link or another case is still the same folder). Only
/// ever used to refuse, so where the rules say so ([`PlatformRules::overlap_folds_case`]),
/// case never counts, whatever the disk does.
pub(crate) fn overlaps(rules: &dyn PlatformRules, a: &Path, b: &Path) -> bool {
    use keitora_tasks::path_key::{disk_key, under};
    let either = |a: &str, b: &str| is_under(a, b) || is_under(b, a);
    let (ta, tb) = (a.to_string_lossy(), b.to_string_lossy());
    let any_case = || {
        either(&ta.to_lowercase(), &tb.to_lowercase())
            || either(&disk_key(a).to_lowercase(), &disk_key(b).to_lowercase())
    };
    either(&ta, &tb) || under(a, b) || under(b, a) || (rules.overlap_folds_case() && any_case())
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

impl HomeScope {
    /// A scope with no lane: no folder is allowed, the live machine is never read
    /// ([`NoLanes`]) and no agent is vetted against anything but `flavor`.
    pub(crate) fn empty(flavor: Flavor) -> HomeScope {
        HomeScope {
            allowed: Vec::new(),
            gate: LiveGate::new(Arc::new(NoLanes)),
            agents: LiveAgents {
                flavor,
                forbidden: Vec::new(),
                server_path: None,
                update_home: None,
            },
        }
    }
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

    /// The gate for a lane in `cwd`: cmd's AutoRun unset (where there is one), and no live pane in or above it,
    /// with folders compared by `rules`.
    fn check(
        &self,
        rules: &dyn PlatformRules,
        cwd: &Path,
    ) -> Result<crate::server::gate::LaneFacts, ServerError> {
        let reads = self.reads.as_ref();
        if reads.has_autorun() {
            crate::server::gate::autorun_clear(reads).map_err(refused)?;
        }
        crate::server::gate::lane_gate(rules, reads, cwd).map_err(refused)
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
    fn pipe_probe(&self) -> EndpointProbe {
        EndpointProbe::Present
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
    /// The system rules the home is built and judged by: the host's own in production
    /// ([`crate::server::platform::current`]), whichever set a test needs otherwise.
    pub rules: &'static dyn PlatformRules,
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
    /// The `PATH` a Mac server starts with; asked for at the first start. `None`: the one it
    /// inherits.
    pub login_path: Option<LoginPath>,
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
pub(crate) fn is_scrubbed(name: &str) -> bool {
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
    /// What the two sockets are served on, API first.
    endpoints: [String; 2],
    root: PathBuf,
    /// The shell every pane runs.
    shell: PathBuf,
    /// Whether the environment the panes' shell starts with says UTF-8.
    utf8: bool,
    rules: &'static dyn PlatformRules,
    login_path: Option<LoginPath>,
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
            rules,
            server,
            data_dir,
            allowed,
            live,
            vars,
            pane_vars,
            app_dir,
            update_home,
            cli_dir,
            login_path,
        } = spec;
        if let Some(a) = allowed.iter().find(|a| !rules.is_lane(a)) {
            return Err(refused(format!(
                "the lane folder {} is not a plain absolute path",
                a.to_string_lossy()
            )));
        }
        if allowed.is_empty() {
            return Err(refused("a home's server needs the lane's worktree"));
        }
        // A home no pane may open in (a UNC profile) only loses the update pane: the lanes
        // still run, and the backend refuses the update with its reason.
        let update_home = update_home.filter(|h| rules.is_lane(h));
        check_pane_vars(&pane_vars)?;
        // The set the backend's launcher vets against too.
        let forbidden = live_agent_forbidden(
            rules.flavor(),
            data_dir,
            Some(&server.bin),
            app_dir.as_deref(),
            profiles(rules, vars).next().map(Path::new),
        );
        let agents = LiveAgents {
            flavor: rules.flavor(),
            forbidden,
            server_path: lookup(vars, "PATH").map(OsStr::to_os_string),
            update_home,
        };
        let mut home = Self::assemble_with(rules, false, server, live, vars, pane_vars, || {
            Ok(HomeScope {
                allowed,
                gate: gate().map_err(refused)?,
                agents,
            })
        })?;
        home.cli_dir = cli_dir.map(|d| (d, lookup(vars, "PATH").map(OsStr::to_os_string)));
        home.login_path = login_path;
        Ok(home)
    }

    /// The home of the server `settings` describe, only to find and stop what runs there
    /// (the installer's and the updater's stop): the same checks as a lane's home, but no
    /// lane, so no pane can be made in it and the live machine is never read.
    pub fn to_stop(
        rules: &'static dyn PlatformRules,
        settings: ServerSettings,
        vars: &[(OsString, OsString)],
    ) -> Result<Self, ServerError> {
        Self::assemble_with(rules, true, settings, &[], vars, Vec::new(), || {
            Ok(HomeScope::empty(rules.flavor()))
        })
    }

    /// The checks and the env of the server `settings` describe, by `rules`. Its `scope` is
    /// made last, once every check has passed. A home only `to_stop` its server needs no
    /// shell.
    fn assemble_with(
        rules: &'static dyn PlatformRules,
        to_stop: bool,
        settings: ServerSettings,
        live: &[PathBuf],
        vars: &[(OsString, OsString)],
        pane_vars: Vec<(String, OsString)>,
        scope: impl FnOnce() -> Result<HomeScope, ServerError>,
    ) -> Result<Self, ServerError> {
        let paths = ServerPaths::new(rules, &settings);
        let ServerSettings {
            bin,
            home,
            life,
            pane_env,
            ..
        } = settings;
        let peers = rules.proof() == OwnershipProof::SocketPeers;
        if !rules.is_home(&home) {
            return Err(refused(if peers {
                "the server's home must be a plain absolute path"
            } else {
                "the server's home must be an absolute drive path"
            }));
        }
        let root = home
            .parent()
            .ok_or_else(|| refused("the server's home has no folder"))?
            .to_path_buf();
        // A home under %USERPROFILE%\.keitora, \.herdr or %KEITORA_HOME% is refused.
        IsolatedTarget::new(bin.clone(), home.clone(), vars)
            .map_err(|e| refused(format!("{e}")))?;
        let mut forbidden: Vec<PathBuf> = live.to_vec();
        for profile in profiles(rules, vars) {
            let profile = PathBuf::from(profile);
            forbidden.push(profile.join(".keitora"));
            forbidden.push(profile.join(".herdr"));
        }
        #[allow(clippy::disallowed_methods)]
        // the live Keitora home this server must stay clear of, from its spawn env
        forbidden.extend(keitora_home(vars));
        if let Some(f) = forbidden.iter().find(|f| overlaps(rules, &home, f)) {
            return Err(refused(format!(
                "the server's home {} overlaps the live home {}",
                home.display(),
                f.display()
            )));
        }
        let bin_dir = bin
            .parent()
            .ok_or_else(|| refused("the bundled binary has no folder"))?;
        if overlaps(rules, &home, bin_dir) {
            return Err(refused(
                "the server's folder and the bundled build's folder overlap",
            ));
        }
        let shell = rules
            .shell(vars)
            .or_else(|e| match peers && to_stop {
                true => Ok(PathBuf::from(STOP_SHELL)),
                false => Err(e),
            })
            .map_err(refused)?;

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
        if peers {
            env.set_var("SHELL", shell.clone().into_os_string());
        }

        let sockets = paths.sockets();
        #[allow(clippy::disallowed_methods)]
        // the live Keitora home this server must stay clear of, from its spawn env
        let live_endpoints: Vec<String> = match keitora_home(vars) {
            Some(kh) => SocketPaths::live(&kh)
                .endpoints(rules)
                .map_err(refused)?
                .to_vec(),
            None => Vec::new(),
        };
        rules
            .check_endpoints(&sockets.api, &sockets.client)
            .map_err(refused)?;
        let endpoints = sockets.endpoints(rules).map_err(refused)?;
        for name in &endpoints {
            if live_endpoints.iter().any(|l| rules.same_endpoint(l, name)) {
                return Err(refused(format!(
                    "{name} is a live {}",
                    endpoint_word(rules)
                )));
            }
        }
        Ok(Self {
            env,
            paths,
            sockets,
            endpoints,
            root,
            shell,
            utf8: says_utf8(vars),
            rules,
            login_path: None,
            scope: scope()?,
            pane_vars,
            cli_dir: None,
            life,
        })
    }

    /// This home's system rules.
    pub fn rules(&self) -> &'static dyn PlatformRules {
        self.rules
    }

    /// What the two sockets are served on, API first.
    pub fn endpoints(&self) -> &[String; 2] {
        &self.endpoints
    }

    /// Where the start record is ([`start_record`]).
    pub fn start_record(&self) -> PathBuf {
        start_record::path(&self.env.home)
    }

    /// Where the launch record is ([`launch_record`]).
    pub fn launch_record(&self) -> PathBuf {
        launch_record::path(&self.env.home)
    }

    /// The bundled build, as the `build-fingerprint` file beside the bundled server names it;
    /// `None` when there is no such file or it names nothing (dev and pinned builds), which is
    /// "unknown" and never another build.
    fn bundled_build(&self, ops: &dyn ServerOps) -> Option<BuildId> {
        herdr_build::read_beside(self.bin().parent()?, |f| ops.read_file(f))
    }

    /// The `PATH` the server starts with, when it isn't the one it inherits.
    pub fn login_path(&self) -> Option<&LoginPath> {
        self.login_path.as_ref()
    }

    /// Whether the process at the other end of both sockets shows whose server it is.
    fn by_peers(&self) -> bool {
        self.rules.proof() == OwnershipProof::SocketPeers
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
    pub fn shell(&self) -> &Path {
        &self.shell
    }

    /// The folder an update pane opens in, and whether panes get a managed CLI folder.
    #[cfg(all(test, target_os = "macos"))]
    pub(crate) fn extras(&self) -> (Option<&Path>, bool) {
        (
            self.scope.agents.update_home.as_deref(),
            self.cli_dir.is_some(),
        )
    }

    /// Refused when the panes' shell can't start the agent at `path` (`None`: any agent).
    pub fn agent_shell(&self, path: Option<&str>) -> Result<(), ServerError> {
        self.rules
            .agent_shell(&self.shell, path, self.utf8)
            .map_err(refused)
    }

    /// Every variable the server is given on top of what it inherits.
    pub fn server_env(&self) -> &[(String, OsString)] {
        &self.env.set
    }

    /// The server's `config.toml`, as every start writes it.
    fn config_text(&self) -> String {
        self.rules.server_config(&self.shell)
    }

    /// The digest of what a start of this home's server is given that is fixed for this app
    /// build and home ([`launch_record::inputs_digest`]): the config text and the
    /// [`launch_record::INPUT_ENV`] variables set on it, a Mac's server context among them.
    /// Nothing copied from the launching process counts, so two launches of one app on one
    /// home agree.
    pub fn start_inputs_digest(&self) -> String {
        let mut env: Vec<(&str, &OsStr)> = self
            .env
            .set
            .iter()
            .map(|(k, v)| (k.as_str(), v.as_os_str()))
            .collect();
        if self.by_peers() && self.life == ServerLife::Detached {
            env.push((MAC_CONTEXT.0, OsStr::new(MAC_CONTEXT.1)));
        }
        launch_record::inputs_digest(&self.config_text(), &env)
    }

    /// The server's own process: `<bin> server`. It inherits the app's env (the user's own
    /// `PATH`, profile and system variables, which its panes need) less what it scrubs. On a
    /// Mac it starts in its home, with the login shell's `PATH` (so this may wait on it).
    pub fn server_command(&self) -> Result<Command, ServerError> {
        let mut cmd = server_command(&self.env, &[]).map_err(ServerError::Isolation)?;
        if self.by_peers() {
            cmd.current_dir(&self.env.home);
            if let Some(path) = &self.login_path {
                cmd.env("PATH", path.get());
            }
            if self.life == ServerLife::Detached {
                cmd.env(MAC_CONTEXT.0, MAC_CONTEXT.1);
            }
        }
        Ok(cmd)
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
        classify_call(self.rules, &words).map_err(from_herdr)?;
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
    /// `pane run <pane> <line>`: on Windows `"<abs>"[ <tail>] & exit`, on a Mac
    /// `exec '<abs>'[ <tail>]`, the tail in its agent's exact grammar ([`live_tail_ok`])
    Run { pane: &'a str, typed: &'a str },
    /// `pane send-text <pane> <text>`
    SendText { pane: &'a str, text: &'a str },
    /// `pane send-text <pane> <chunk>`: one chunk of a bracketed paste
    /// ([`keitora_term::stream::herdr_paste::is_paste_chunk`]).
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

/// A typed agent run: exactly a line `rules` make ([`PlatformRules::is_run_line`]).
fn quoted<'a>(rules: &dyn PlatformRules, s: &'a str) -> Option<&'a str> {
    rules.is_run_line(s).then_some(s)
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
/// in the live grammar, as `rules` make it).
pub fn classify_call<'a>(
    rules: &dyn PlatformRules,
    args: &[&'a str],
) -> Result<ServerCall<'a>, HerdrError> {
    let call = match *args {
        ["status", "server", "--json"] => Some(ServerCall::Status),
        ["pane", "list"] => Some(ServerCall::List),
        ["agent", "list"] => Some(ServerCall::Agents),
        ["server", "stop"] => Some(ServerCall::Stop),
        ["pane", "close", pane] => value(pane).map(|pane| ServerCall::Close { pane }),
        ["pane", "run", pane, typed] => match (value(pane), quoted(rules, typed)) {
            (Some(pane), Some(typed)) => Some(ServerCall::Run { pane, typed }),
            _ => None,
        },
        ["pane", "send-text", pane, text] => match (value(pane), typed_text(text)) {
            (Some(pane), Some(text)) => Some(ServerCall::SendText { pane, text }),
            (Some(pane), None) if keitora_term::stream::herdr_paste::is_paste_chunk(text) => {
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
    /// The process's start time, in the system's own unit ([`ProcessFacts::start_time`]).
    pub start_time: u64,
    pub version: Option<String>,
    /// An adopted server was started with other inputs than this app would start it with
    /// (its launch record's digest differs): a restart would apply them. Never set by a
    /// fresh start, nor when the record can't tell.
    pub inputs_changed: bool,
}

impl Started {
    /// The server's process.
    pub fn id(&self) -> ProcessId {
        ProcessId {
            pid: self.pid,
            start_time: self.start_time,
        }
    }
}

/// The log line of a verified start: the server's PID and version, its herdr home and its
/// API endpoint.
pub fn started_log_line(started: &Started, home: &ServerHome) -> String {
    format!(
        "managed server started: pid {}, version {}, home {}, {} {}",
        started.pid,
        started.version.as_deref().unwrap_or("unknown"),
        home.home().display(),
        endpoint_word(home.rules),
        home.endpoints[0],
    )
}

/// What an endpoint is called.
fn endpoint_word(rules: &dyn PlatformRules) -> &'static str {
    match rules.proof() {
        OwnershipProof::Markers => "pipe",
        OwnershipProof::SocketPeers => "socket",
    }
}

/// The user's home folders, as `vars` name them.
fn profiles<'a>(
    rules: &dyn PlatformRules,
    vars: &'a [(OsString, OsString)],
) -> impl Iterator<Item = &'a OsStr> {
    rules
        .profile_vars()
        .iter()
        .filter_map(move |name| lookup(vars, name))
}

/// What a home's sockets and start record say before anything is done there.
#[derive(Debug, Clone, PartialEq, Eq)]
enum HomeState {
    /// Nothing runs there.
    Empty,
    /// Something answers, or may.
    Answers,
    /// Nothing answers, but a server may still run; why.
    Doubt(String),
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

/// Why [`Server::check_peers`] doesn't hold.
enum NotReady {
    /// A socket doesn't answer, or not with a process.
    Silent(String),
    /// The start record speaks against it.
    Record(String),
    Refused(ServerError),
    /// It passes every check but one: the file at the bundled path is no longer the one it
    /// runs, as after an update replaced the build. `recorded`: the start record names it,
    /// so this app started it.
    Replaced {
        id: ProcessId,
        recorded: bool,
    },
}

impl From<NotReady> for ServerError {
    fn from(n: NotReady) -> ServerError {
        match n {
            NotReady::Silent(why) | NotReady::Record(why) => ServerError::NotOurs(why),
            NotReady::Refused(e) => e,
            NotReady::Replaced { id, .. } => ServerError::NotOurs(moved(id.pid)),
        }
    }
}

/// Why the server `pid` is refused when its program can't be shown to be the bundled one.
fn moved(pid: u32) -> String {
    format!(
        "the terminal server's program was moved, replaced or deleted; quit its sessions, \
         then end process {pid}"
    )
}

/// Why the server `pid` of an earlier build, whose program was replaced, is refused.
fn old_build(pid: u32, why: &str) -> String {
    format!(
        "the terminal server's program was replaced by another build, and the app couldn't \
         stop the old build's server ({why}); quit its sessions, then end process {pid}"
    )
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
        id: ProcessId,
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
    /// The server adopted by its launch record rather than by its program's file, and the
    /// image the system reported for it then (possibly empty): it is ended by that image
    /// ([`ServerOps::kill_recorded`]), since the bundled path no longer names its program.
    record_adopted: Mutex<Option<(ProcessId, String)>>,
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
            record_adopted: Mutex::new(None),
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
        self.home.scope.gate.check(self.home.rules, cwd)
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
                Run::Running(Held::Detached { id, .. }) => {
                    if self.home.by_peers() {
                        !self.ended(*id)
                    } else {
                        self.ops.process(id.pid).is_some_and(|f| f.alive)
                    }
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
                        started_log_line(started, &self.home)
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
        let state = self.home_state();
        if state != HomeState::Empty {
            match (self.home.life, state) {
                (ServerLife::KillOnClose, _) => return Err(ServerError::AlreadyRunning),
                (ServerLife::Detached, HomeState::Doubt(why)) => {
                    return Err(ServerError::NotOurs(why))
                }
                (ServerLife::Detached, _) => {
                    if let Some(mut s) = self.adopt()? {
                        s.inputs_changed = self.inputs_changed(s.id());
                        let held = Held::Detached {
                            id: s.id(),
                            adopted: true,
                        };
                        return Ok((held, Ensured::Adopted(s)));
                    }
                    // An earlier build's server was stopped: start afresh.
                }
            }
        }
        self.prepare()?;
        let cmd = self.home.server_command()?;
        match self.home.life {
            ServerLife::KillOnClose => {
                let mut process = self
                    .ops
                    .spawn_kill_on_close(cmd, &self.home.log_dir())
                    .map_err(ServerError::Isolation)?;
                match self.verify_start(process.as_mut()) {
                    Ok(started) => Ok((Held::Job(process), Ensured::Started(started))),
                    Err(e) => {
                        // Never leave what this start spawned behind: it is all in the Job.
                        let pid = process.pid();
                        let _ = process.terminate_job();
                        drop(process);
                        self.forget_record(|id| id.pid == pid && self.ended(id));
                        Err(e)
                    }
                }
            }
            ServerLife::Detached => {
                let pid = self
                    .ops
                    .spawn_detached(cmd, &self.home.log_dir())
                    .map_err(ServerError::Isolation)?;
                // Read before anything else: what a failed start may end, and no other.
                let spawned = match self.home.by_peers() {
                    true => self.ops.process(pid),
                    false => None,
                };
                match self.verify_detached(pid, spawned.as_ref()) {
                    Ok(started) => {
                        // Only a verified start is recorded: a failed one leaves nothing.
                        self.write_launch(started.id());
                        let held = Held::Detached {
                            id: started.id(),
                            adopted: false,
                        };
                        Ok((held, Ensured::Started(started)))
                    }
                    Err(e) => {
                        // Never leave what this start spawned behind, if it is still ours.
                        let facts = if self.home.by_peers() {
                            spawned.filter(|f| f.start_time != 0)
                        } else {
                            self.ops.process(pid).filter(|f| self.runs_bin(f))
                        };
                        if let Some(f) = facts {
                            self.end_started(Held::Detached {
                                id: ProcessId {
                                    pid,
                                    start_time: f.start_time,
                                },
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
                let pid = p.pid();
                let _ = p.terminate_job();
                drop(p);
                self.forget_record(|id| id.pid == pid && self.ended(id));
            }
            Held::Detached { id, .. } if self.home.by_peers() => {
                if !self.ended(id) {
                    if let Err(e) = self.end(id) {
                        log::warn!(
                            target: "keitora::server",
                            "process {} of a start that failed was left running: {e}",
                            id.pid
                        );
                    }
                }
                // A record of a process that still runs stays: it only ever refuses.
                if self.wait_ended(id) {
                    self.forget_record(|r| r == id);
                }
            }
            Held::Detached { id, .. } => {
                if self.still_ours(id) {
                    let _ = self.end(id);
                }
                self.forget_record(|r| r == id && self.ended(r));
            }
        }
    }

    /// End the process `id`, which the ops check again first ([`ServerOps::kill`]). A server
    /// adopted by its launch record ([`Self::check_program`]) no longer runs the file at the
    /// bundled path, so that path would refuse it: it is ended by the image the system
    /// reported for it at the adoption instead ([`ServerOps::kill_recorded`]), with the same
    /// user and start-time checks. An empty image stays an exact expectation (the system must
    /// still read no path for it), which is never looser than its PID and start time alone,
    /// and never any program at all.
    fn end(&self, id: ProcessId) -> io::Result<()> {
        let recorded = lock(&self.record_adopted)
            .as_ref()
            .filter(|(adopted, _)| *adopted == id)
            .map(|(_, image)| image.clone());
        if let Some(image) = recorded {
            return self.ops.kill_recorded(id, Path::new(&image));
        }
        let image = self.ops.kernel_path(self.home.bin())?;
        self.ops.kill(id, &image)
    }

    /// Whether `id` is gone: no such process, or another one on a reused PID. One whose
    /// program can't be read still runs. (Where markers show whose a server is: no longer
    /// ours.)
    fn ended(&self, id: ProcessId) -> bool {
        if !self.home.by_peers() {
            return !self.still_ours(id);
        }
        match self.ops.process(id.pid) {
            None => true,
            Some(f) => !f.alive || (f.start_time != 0 && f.start_time != id.start_time),
        }
    }

    /// Wait for `id` to end, for as long as the rules allow after a stop.
    fn wait_ended(&self, id: ProcessId) -> bool {
        for _ in 0..self.stop_polls() {
            if self.ended(id) {
                return true;
            }
            self.ops.sleep(POLL);
        }
        false
    }

    /// How many polls a stop waits for what it stopped to end.
    fn stop_polls(&self) -> u32 {
        (self.home.rules.stop_wait().as_millis() / POLL.as_millis()) as u32
    }

    /// The start record as it is now.
    fn record(&self) -> Record {
        Record::of(self.ops.read_file(&self.home.start_record()))
    }

    /// The launch record as it is now.
    fn launch(&self) -> LaunchRecord {
        LaunchRecord::of(self.ops.read_file(&self.home.launch_record()))
    }

    /// The build fingerprint of the server running in this home now, as its launch record
    /// names it: only when the record names a process that is alive with the start time it
    /// recorded. `None` for no record, an unreadable one, one with no fingerprint (dev and
    /// pinned builds), or one whose process has ended or whose PID now belongs to another.
    /// It never shows the process is this home's server, so it may only ever spare a stop of
    /// a server whose build it names, never start or adopt one.
    pub fn running_build(&self) -> Option<String> {
        let LaunchRecord::Names(launch) = self.launch() else {
            return None;
        };
        let facts = self.ops.process(launch.id.pid)?;
        if !facts.alive || facts.start_time != launch.id.start_time {
            return None;
        }
        launch.fingerprint
    }

    /// Note which build the verified start `id` runs. The record is advisory (its absence
    /// means "unknown"), so a failure to write it is logged and the start goes on.
    fn write_launch(&self, id: ProcessId) {
        let launch = Launch {
            id,
            fingerprint: self.home.bundled_build(&*self.ops).map(|b| b.fingerprint),
            inputs: Some(self.home.start_inputs_digest()),
        };
        let path = self.home.launch_record();
        if let Err(e) = self.ops.replace_file(&path, &launch_record::text(&launch)) {
            log::warn!(
                target: "keitora::server",
                "the launch record {} wasn't written: {e}",
                path.display()
            );
        }
    }

    /// Whether the adopted server `id` was started with other inputs than this app's: its
    /// launch record names it and holds a digest unlike [`ServerHome::start_inputs_digest`].
    /// A record with no digest (an older build's), of another process or unreadable says
    /// nothing, and nothing changed.
    fn inputs_changed(&self, id: ProcessId) -> bool {
        let changed = self
            .launch()
            .naming(id)
            .and_then(|l| l.inputs.as_deref())
            .is_some_and(|i| i != self.home.start_inputs_digest());
        if changed {
            log::info!(
                target: "keitora::server",
                "the adopted server {} was started with other settings; a restart applies them",
                id.pid
            );
        }
        changed
    }

    /// Delete the records of a server that ended: the launch record (on every system) and the
    /// start record (where sockets' peers show whose a server is), each when there is one and
    /// `gone` says what it names is.
    fn forget_record(&self, gone: impl Fn(ProcessId) -> bool) {
        if matches!(self.launch(), LaunchRecord::Names(l) if gone(l.id)) {
            let _ = self.ops.remove(&self.home.launch_record());
        }
        if !self.home.by_peers() {
            return;
        }
        if matches!(self.record(), Record::Names(id) if gone(id)) {
            let _ = self.ops.remove(&self.home.start_record());
        }
    }

    /// Note that this start spawned `id`.
    fn write_record(&self, id: ProcessId) -> Result<(), ServerError> {
        self.ops
            .replace_file(&self.home.start_record(), &start_record::text(id))
            .map_err(|e| refused(format!("writing the start record: {e}")))
    }

    /// Whether anything runs, or may run, in the home.
    fn home_state(&self) -> HomeState {
        let answers = self
            .home
            .endpoints
            .iter()
            .any(|name| self.ops.endpoint_probe(name) != EndpointProbe::Absent);
        if answers {
            return HomeState::Answers;
        }
        if self.home.by_peers() {
            if let Err(why) = start_record::clear(&self.record(), |pid| self.ops.process(pid)) {
                return HomeState::Doubt(why);
            }
        }
        HomeState::Empty
    }

    /// The folders that must be this user's alone, with the sockets in each.
    fn private_dirs(&self) -> [(&Path, Vec<&Path>); 2] {
        let sockets = &self.home.sockets;
        let dir = sockets.api.parent().unwrap_or(self.home.home());
        [
            (self.home.home(), Vec::new()),
            (dir, vec![&sockets.api, &sockets.client]),
        ]
    }

    /// Whether the process at the other end of both sockets is this home's server, and (once
    /// held) `pid` started at `start_time`. Every condition must hold; the first that
    /// doesn't refuses, and nothing is sent or ended.
    fn check_peers(&self, pid: Option<u32>, start_time: Option<u64>) -> Result<Started, NotReady> {
        let no = |why: String| NotReady::Refused(ServerError::NotOurs(why));
        for (dir, sockets) in self.private_dirs() {
            self.ops.check_private(dir, &sockets).map_err(no)?;
        }
        let [api, client] = &self.home.endpoints;
        let peer = |name: &str| {
            self.ops.endpoint_peer(name).filter(|p| p.pid > 1).ok_or({
                NotReady::Silent(format!("no process can be read behind the socket {name}"))
            })
        };
        let (a, c) = (peer(api)?, peer(client)?);
        if a.pid != c.pid {
            return Err(no(format!(
                "the two sockets are served by {} and {}",
                a.pid, c.pid
            )));
        }
        if pid.is_some_and(|pid| pid != a.pid) {
            return Err(no(format!(
                "the server's socket is served by {}, not {}",
                a.pid,
                pid.unwrap_or_default()
            )));
        }
        let me = self
            .ops
            .user()
            .ok_or_else(|| no("this user can't be read".into()))?;
        if a.uid != Some(me) || c.uid != Some(me) {
            return Err(no(format!("{} runs as another user", a.pid)));
        }
        let facts = self
            .ops
            .process(a.pid)
            .filter(|f| f.alive)
            .ok_or_else(|| no(format!("{} no longer runs", a.pid)))?;
        let current = self.check_program(a.pid, &facts, me).map_err(no)?;
        if start_time.is_some_and(|t| t != facts.start_time) {
            return Err(no(format!(
                "{} is another process now (a reused PID)",
                a.pid
            )));
        }
        let id = ProcessId {
            pid: a.pid,
            start_time: facts.start_time,
        };
        let record = self.record();
        if current {
            start_record::agrees(&record, id, |pid| self.ops.process(pid))
                .map_err(NotReady::Record)?;
        }
        if peer(api)? != a || self.ops.process(a.pid).as_ref() != Some(&facts) {
            return Err(no(format!("{} changed while it was checked", a.pid)));
        }
        if !current {
            return Err(NotReady::Replaced {
                id,
                recorded: record == Record::Names(id),
            });
        }
        Ok(Started {
            pid: a.pid,
            start_time: facts.start_time,
            version: None,
            inputs_changed: false,
        })
    }

    /// Whether `facts` are of a process of the user `me` running the bundled build: `true`
    /// when it runs the file at the bundled path now, `false` when it passes every check but
    /// that file has since been replaced (an earlier build's server).
    ///
    /// A server whose launch record shows it runs this very build
    /// ([`Self::same_build_by_record`]) counts as running the file at the bundled path even
    /// when the system now names its program otherwise (none, or another path to a file of
    /// the same name), as after an update swapped the app bundle under it. Its ownership is
    /// still shown by the private folders, both sockets' one peer, the user and the start
    /// record ([`Self::check_peers`]).
    fn check_program(&self, pid: u32, facts: &ProcessFacts, me: u32) -> Result<bool, String> {
        if facts.uid != Some(me) {
            return Err(format!("{pid} runs as another user"));
        }
        let bin = self
            .ops
            .kernel_path(self.home.bin())
            .map_err(|_| moved(pid))?;
        let same = !facts.image.is_empty()
            && self
                .home
                .rules
                .same_image(&facts.image, &bin.to_string_lossy());
        let id = ProcessId {
            pid,
            start_time: facts.start_time,
        };
        let by_record = self.same_build_by_record(id);
        if !same {
            let named =
                facts.image.is_empty() || Path::new(&facts.image).file_name() == bin.file_name();
            if !(named && by_record) {
                return Err(match facts.image.is_empty() {
                    true => moved(pid),
                    false => format!("{pid} runs {}, not the bundled build", facts.image),
                });
            }
        }
        let by_file = same && self.ops.runs_file(pid, &bin);
        if facts.start_time == 0 {
            return Err(format!("{pid} has no readable start time"));
        }
        // Remember how it passed: one that passed by its record alone is ended by the image
        // the system reports for it now ([`Self::end`]).
        let mut adopted = lock(&self.record_adopted);
        if !by_file && by_record {
            *adopted = Some((id, facts.image.clone()));
        } else if adopted.as_ref().is_some_and(|(a, _)| *a == id) {
            *adopted = None;
        }
        Ok(by_file || by_record)
    }

    /// Whether the launch record shows `id` runs the bundled build: the bundled build has a
    /// fingerprint, and the record names `id` (its PID and start time) with that fingerprint.
    fn same_build_by_record(&self, id: ProcessId) -> bool {
        let Some(bundled) = self.home.bundled_build(&*self.ops) else {
            return false;
        };
        self.recorded_fingerprint(id)
            .is_some_and(|f| f == bundled.fingerprint)
    }

    /// The fingerprint the launch record gives the process `id`: `None` when the record
    /// names another process or no fingerprint.
    fn recorded_fingerprint(&self, id: ProcessId) -> Option<String> {
        self.launch().naming(id).and_then(|l| l.fingerprint.clone())
    }

    /// Whether the adopted server `id`, which reports `version`, runs another build than the
    /// bundled one (where markers show whose a server is); its server is then retired and a
    /// fresh one started. Unknown is the bundled build: a build with no fingerprint (dev and
    /// pinned), and a server whose record says nothing and whose version is unknown or the
    /// bundled one. Otherwise the launch record's fingerprint decides, then the version.
    fn runs_another_build(&self, id: ProcessId, version: Option<&str>) -> bool {
        let Some(bundled) = self.home.bundled_build(&*self.ops) else {
            return false;
        };
        match self.recorded_fingerprint(id) {
            Some(f) => f != bundled.fingerprint,
            None => version.is_some_and(|v| v != bundled.version),
        }
    }

    /// Stop `id`, this app's server from an earlier build (on a Mac: its start record names
    /// it, its program's file was replaced since; on Windows: its launch record or version
    /// names another build, [`Self::runs_another_build`]): its own `server stop` over its socket,
    /// made by the bundled build as every call is, then a bounded wait for it to end and both
    /// sockets to go. It is never signalled or ended by PID here; any failure refuses, saying
    /// why. A new bundled build whose protocol the old server doesn't speak can fail the stop,
    /// which then refuses as any failure does.
    fn retire_old_build(&self, id: ProcessId) -> Result<(), ServerError> {
        let fail = |why: String| ServerError::NotOurs(old_build(id.pid, &why));
        let cmd = self.home.command(&["server".into(), "stop".into()])?;
        match self
            .ops
            .run(cmd, "server stop", self.home.rules.stop_deadline())
        {
            Ok(out) if out.success => {}
            Ok(out) => return Err(fail(format!("its stop failed: {}", out.stderr.trim()))),
            Err(e) => return Err(fail(format!("its stop failed: {e}"))),
        }
        let limit = self.home.rules.stop_wait();
        let waited = self.ops.wait_exit(id, limit);
        if !self.ended(id) {
            return Err(fail(match waited {
                Err(e) => format!("it can't be waited on: {e}"),
                Ok(_) => format!("it still ran {}s after its stop", limit.as_secs()),
            }));
        }
        if self
            .home
            .endpoints
            .iter()
            .any(|name| self.ops.endpoint_probe(name) != EndpointProbe::Absent)
        {
            return Err(fail("its sockets are still there".into()));
        }
        self.forget_record(|r| r == id);
        log::info!(
            target: "keitora::server",
            "stopped the terminal server of an earlier build: pid {}",
            id.pid
        );
        Ok(())
    }

    /// Wait until both sockets answer as the child `id`, while `alive`.
    fn wait_ready(
        &self,
        id: ProcessId,
        mut alive: impl FnMut() -> bool,
    ) -> Result<Started, ServerError> {
        let until = Instant::now() + START_LIMIT;
        let mut polls = 0;
        loop {
            if !alive() {
                return Err(ServerError::Down("the server exited while starting".into()));
            }
            // Another process behind either socket is the end of it, even while the other
            // socket is silent.
            for name in &self.home.endpoints {
                if let Some(p) = self.ops.endpoint_peer(name).filter(|p| p.pid != id.pid) {
                    return Err(ServerError::NotOurs(format!(
                        "the server's socket is served by {}, not the child {}",
                        p.pid, id.pid
                    )));
                }
            }
            let why = match self.check_peers(Some(id.pid), Some(id.start_time)) {
                Ok(started) => {
                    // A start that lost to this one may have left its own.
                    if self.record() != Record::Names(id) {
                        self.write_record(id)?;
                    }
                    return Ok(started);
                }
                Err(e @ (NotReady::Refused(_) | NotReady::Replaced { .. })) => return Err(e.into()),
                Err(NotReady::Silent(why) | NotReady::Record(why)) => why,
            };
            polls += 1;
            if polls >= START_POLLS || Instant::now() >= until {
                return Err(ServerError::Down(format!(
                    "the server wasn't ready in time: {why}"
                )));
            }
            self.ops.sleep(POLL);
        }
    }

    /// Whether `f` is a live process of the bundled build.
    fn runs_bin(&self, f: &ProcessFacts) -> bool {
        f.alive
            && self
                .ops
                .kernel_path(self.home.bin())
                .is_ok_and(|bin| self.home.rules.same_image(&f.image, &bin.to_string_lossy()))
    }

    /// Whether `id` still runs, on the bundled build: checked again right before every kill,
    /// so a reused PID is never ended.
    fn still_ours(&self, id: ProcessId) -> bool {
        self.ops
            .process(id.pid)
            .is_some_and(|f| self.runs_bin(&f) && f.start_time == id.start_time)
    }

    /// The config, rewritten, and the session files, deleted: nothing is restored.
    fn prepare(&self) -> Result<(), ServerError> {
        let io = |what: &str, e: io::Error| refused(format!("{what}: {e}"));
        if self.home.by_peers() {
            self.ops
                .kernel_path(self.home.bin())
                .map_err(|e| io("reading the bundled build", e))?;
            for (dir, sockets) in self.private_dirs() {
                self.ops
                    .private_dir(dir)
                    .map_err(|e| io("creating the server's folder", e))?;
                self.ops.check_private(dir, &sockets).map_err(refused)?;
            }
        }
        self.ops
            .write_file(&self.home.config_path(), &self.home.config_text())
            .map_err(|e| io("writing the config", e))?;
        for path in self.home.session_paths() {
            self.ops
                .remove(&path)
                .map_err(|e| io("deleting the session files", e))?;
        }
        // A fresh start follows, so any launch record is stale. It only ever informs, so one
        // that can't be deleted holds nothing back (the start's own record replaces it).
        let launch = self.home.launch_record();
        if let Err(e) = self.ops.remove(&launch) {
            log::warn!(
                target: "keitora::server",
                "a stale launch record {} wasn't deleted: {e}",
                launch.display()
            );
        }
        // A server that crashed never removed its markers; nothing answers its pipes now, so
        // they are stale, and the start must wait for the child's own. (On a Mac the paths are
        // the sockets themselves, which only the server ever deletes.)
        if !self.home.by_peers() {
            for marker in [&self.home.sockets.api, &self.home.sockets.client] {
                self.ops
                    .remove(marker)
                    .map_err(|e| io("deleting a stale marker", e))?;
            }
        }
        self.ops
            .create_dir_all(&self.home.log_dir())
            .map_err(|e| io("creating the log folder", e))
    }

    /// Both markers name the child; the status runs on our socket, with no detached daemon;
    /// then the ownership check. Gives what the start learned.
    fn verify_start(&self, p: &mut dyn ServerProcess) -> Result<Started, ServerError> {
        let pid = p.pid();
        if self.home.by_peers() {
            let id = self.spawned_id(pid, self.ops.process(pid).as_ref())?;
            self.write_record(id)?;
            self.wait_ready(id, || matches!(p.try_wait(), Ok(None)))?;
        } else {
            self.wait_markers(pid, || matches!(p.try_wait(), Ok(None)))?;
        }
        let start_time = self.check_ours(p)?.start_time;
        let version = self.verify_status()?;
        Ok(Started {
            pid,
            start_time,
            version,
            inputs_changed: false,
        })
    }

    /// The child `pid` a start just spawned, as `facts` read it.
    fn spawned_id(&self, pid: u32, facts: Option<&ProcessFacts>) -> Result<ProcessId, ServerError> {
        match facts {
            Some(f) if f.alive && f.start_time != 0 => Ok(ProcessId {
                pid,
                start_time: f.start_time,
            }),
            Some(f) if f.alive => Err(ServerError::NotOurs(format!(
                "the start time of the new server {pid} can't be read; it may still run"
            ))),
            _ => Err(ServerError::Down("the server exited while starting".into())),
        }
    }

    /// [`Self::verify_start`] for a detached child `pid`, as `spawned` read it right after
    /// the spawn: no Job, so the ownership check is its endpoints and its image.
    fn verify_detached(
        &self,
        pid: u32,
        spawned: Option<&ProcessFacts>,
    ) -> Result<Started, ServerError> {
        if self.home.by_peers() {
            let id = self.spawned_id(pid, spawned)?;
            self.write_record(id)?;
            let mut started = self.wait_ready(id, || !self.ended(id))?;
            started.version = self.verify_status()?;
            return Ok(started);
        }
        self.wait_markers(pid, || self.ops.process(pid).is_some_and(|f| f.alive))?;
        let start_time = self.check_detached(pid, None)?.start_time;
        let version = self.verify_status()?;
        Ok(Started {
            pid,
            start_time,
            version,
            inputs_changed: false,
        })
    }

    /// Adopt the detached server answering our pipes: its pipe's PID runs the bundled build,
    /// both markers name that PID and were written after it started (on a Mac: see
    /// [`Self::check_peers`]), and the status answers on our socket. Any doubt refuses, and
    /// nothing is ended. This app's server of an earlier build is stopped instead
    /// ([`Self::retire_old_build`]): `None`, and the home is then empty. On a Mac that is one
    /// that passes every check but runs a file since replaced, and the start record names it;
    /// on Windows, one whose launch record or reported version names another build than the
    /// bundled one ([`Self::runs_another_build`]).
    fn adopt(&self) -> Result<Option<Started>, ServerError> {
        if self.home.by_peers() {
            return match self.check_peers(None, None) {
                Ok(mut started) => {
                    started.version = self.verify_status()?;
                    Ok(Some(started))
                }
                Err(NotReady::Replaced { id, recorded: true }) => {
                    self.retire_old_build(id).map(|()| None)
                }
                Err(NotReady::Replaced { id, .. }) => Err(ServerError::NotOurs(old_build(
                    id.pid,
                    "its start record doesn't name it",
                ))),
                Err(e) => Err(e.into()),
            };
        }
        let api = &self.home.endpoints[0];
        let pid =
            self.ops.endpoint_peer(api).map(|p| p.pid).ok_or_else(|| {
                ServerError::NotOurs("the server's pipe has no readable PID".into())
            })?;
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
        let id = ProcessId {
            pid,
            start_time: facts.start_time,
        };
        if self.runs_another_build(id, version.as_deref()) {
            return self.retire_old_build(id).map(|()| None);
        }
        Ok(Some(Started {
            pid,
            start_time: facts.start_time,
            version,
            inputs_changed: false,
        }))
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
        let want = self.home.sockets.api.to_string_lossy();
        let same = |s: &str| self.home.rules.same_path(s, &want);
        if !facts.socket.as_deref().is_some_and(same) {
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
        if self.home.by_peers() {
            let gone = || ServerError::Down(format!("{pid} no longer runs"));
            let facts = self.ops.process(pid).ok_or_else(gone)?;
            let id = ProcessId {
                pid,
                start_time: start_time.unwrap_or(facts.start_time),
            };
            if self.ended(id) {
                return Err(gone());
            }
            self.check_peers(Some(pid), start_time)?;
            return Ok(facts);
        }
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
        match self
            .ops
            .endpoint_peer(&self.home.endpoints[0])
            .map(|p| p.pid)
        {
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
        if self.home.by_peers() {
            match p.job_pids() {
                Ok(pids) if pids.contains(&pid) => {}
                Ok(_) => return Err(ServerError::NotOurs(format!("{pid} is not in its group"))),
                Err(e) => {
                    return Err(ServerError::NotOurs(format!(
                        "the group can't be read: {e}"
                    )))
                }
            }
            return self.check_detached(pid, None);
        }
        match self
            .ops
            .endpoint_peer(&self.home.endpoints[0])
            .map(|p| p.pid)
        {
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
        let id = match &mut *self.lock() {
            Run::Running(Held::Job(p)) => return self.check_ours(p.as_mut()).map(|_| ()),
            Run::Running(Held::Detached { id, .. }) => *id,
            Run::Starting { .. } => return Err(ServerError::Down("it is still starting".into())),
            Run::Idle => return Err(ServerError::Down("it was never started".into())),
        };
        // Reading a busy Mac socket can wait a moment, so not under the lock.
        self.check_detached(id.pid, Some(id.start_time)).map(|_| ())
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
        self.call_labeled_probed(&keitora_probe_counters::Global, args, label, deadline)
    }

    /// [`Self::call_labeled`], counting the call in `probe`. It runs through the ops' `run`,
    /// which does not count on its own, so each call is counted here exactly once.
    fn call_labeled_probed(
        &self,
        probe: &impl keitora_probe_counters::Probe,
        args: &[&str],
        label: &str,
        deadline: Duration,
    ) -> Result<RawOutput, ServerError> {
        let args: Vec<String> = args.iter().map(|s| s.to_string()).collect();
        let cmd = self.home.command(&args)?;
        self.checked()?;
        probe.inc(keitora_probe_counters::Counter::HerdrSpawn);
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
            Held::Detached { id, .. } => self.stop_detached(id),
        }
    }

    /// Stop the home's server whoever started it (the installer's and the updater's stop):
    /// the one this process runs, else a detached one that answers the home's pipes and
    /// passes every ownership check of an adoption, which is then stopped as one this
    /// process holds ([`Server::stop`]). Nothing answering is nothing to stop; something
    /// answering that isn't ours is refused and left alone ([`ServerError::NotOurs`]). This
    /// app's server of an earlier build is stopped by its own `server stop` alone
    /// (see `adopt`).
    pub fn stop_found(&self) -> Result<StopFound, ServerError> {
        if !matches!(*self.lock(), Run::Idle) {
            return self.stop().map(|()| StopFound::Stopped);
        }
        match self.home_state() {
            HomeState::Empty => return Ok(StopFound::NothingRan),
            HomeState::Doubt(why) => return Err(ServerError::NotOurs(why)),
            HomeState::Answers => {}
        }
        match self.adopt()? {
            Some(s) => self.stop_detached(s.id()).map(|()| StopFound::Stopped),
            // An earlier build's server, stopped by its own `server stop`.
            None => Ok(StopFound::Stopped),
        }
    }

    fn stop_job(&self, mut process: Box<dyn ServerProcess>) -> Result<(), ServerError> {
        let pid = process.pid();
        let checked = self.check_ours(process.as_mut());
        if checked.is_ok() {
            if let Ok(cmd) = self.home.command(&["server".into(), "stop".into()]) {
                let _ = self
                    .ops
                    .run(cmd, "server stop", self.home.rules.stop_deadline());
            }
        }
        let terminated = process.terminate_job();
        let mut empty = false;
        for _ in 0..self.stop_polls() {
            if matches!(process.job_pids(), Ok(p) if p.is_empty()) {
                empty = true;
                break;
            }
            self.ops.sleep(POLL);
        }
        self.forget_panes();
        let gone = self.ops.process(pid).is_none_or(|f| !f.alive);
        if gone {
            self.forget_record(|id| id.pid == pid);
        }
        *lock(&self.last_stop) = Some(Stopped {
            pid,
            job_empty: empty,
            process_gone: gone,
        });
        if let Err(ServerError::NotOurs(m)) = checked {
            return Err(ServerError::NotOurs(m));
        }
        let group = if self.home.by_peers() { "group" } else { "Job" };
        terminated.map_err(|e| ServerError::Down(format!("terminating the {group}: {e}")))?;
        if !empty {
            return Err(ServerError::Down(format!(
                "the {group} still holds processes"
            )));
        }
        Ok(())
    }

    /// A detached server's stop: no Job to end, so `server stop`, a wait, and an end of the
    /// process only while it is still ours.
    fn stop_detached(&self, id: ProcessId) -> Result<(), ServerError> {
        let pid = id.pid;
        self.forget_panes();
        let record = |gone: bool| {
            if gone {
                self.forget_record(|r| r == id);
            }
            *lock(&self.last_stop) = Some(Stopped {
                pid,
                job_empty: gone,
                process_gone: gone,
            });
        };
        match self.check_detached(pid, Some(id.start_time)) {
            Ok(_) => {}
            // It already ended: nothing to stop.
            Err(ServerError::Down(_)) => {
                record(true);
                return Ok(());
            }
            Err(e) => {
                record(self.ended(id));
                return Err(e);
            }
        }
        if let Ok(cmd) = self.home.command(&["server".into(), "stop".into()]) {
            let _ = self
                .ops
                .run(cmd, "server stop", self.home.rules.stop_deadline());
        }
        if self.wait_ended(id) {
            record(true);
            return Ok(());
        }
        // Checked again right before the end: a reused PID is never ended.
        if !self.ended(id) {
            if let Err(e) = self.end(id) {
                record(false);
                return Err(ServerError::Down(format!("ending {pid}: {e}")));
            }
        }
        let gone = if self.home.by_peers() {
            self.wait_ended(id)
        } else {
            self.ended(id)
        };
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
    /// CLI's update pane. Its env is checked as a lane's, [`NO_CWD_EXE`] (read by `cmd` only)
    /// is added to it on Windows, and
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
        let same = |p: &Path| self.home.rules.same_path(&p.to_string_lossy(), cwd_s);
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
        if update_pane && !self.home.by_peers() {
            env.push((NO_CWD_EXE.0.into(), NO_CWD_EXE.1.into()));
        }
        let live_agent = match agent {
            None => None,
            Some(exe) => {
                let path = check_live_agent_path(&scope.agents, exe)?.path;
                self.home.agent_shell(Some(path))?;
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
        let facts = scope.gate.check(self.home.rules, cwd)?;
        *lock(&self.last_exclusive) = Some(facts);
        // Past every check: the managed CLI's folder first on a real-projects pane's `PATH`
        // (an agent's folder next), then the server's own. Without it a plain shell keeps the
        // server's `PATH`.
        let login = self
            .home
            .login_path
            .as_ref()
            .map(|p| p.get().to_os_string());
        let cli = self
            .home
            .cli_dir
            .as_ref()
            .and_then(|(d, p)| Some((d.get(self.home.rules)?, login.as_ref().or(p.as_ref()))));
        let live_agent = match (live_agent, cli) {
            (Some((path, dir, server_path)), cli) => {
                let front: Vec<&str> = cli
                    .map(|(c, _)| c)
                    .into_iter()
                    .chain([dir.as_str()])
                    .collect();
                env.push((
                    "PATH".into(),
                    pane_path_front(
                        self.home.rules.flavor(),
                        &front,
                        login.as_deref().or(server_path.as_deref()),
                    ),
                ));
                Some(path)
            }
            (None, Some((c, server_path))) => {
                env.push((
                    "PATH".into(),
                    pane_path_front(
                        self.home.rules.flavor(),
                        &[c],
                        server_path.map(OsString::as_os_str),
                    ),
                ));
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

    /// Type the agent at `exe` (quoted) and the words of `tail` into a pane this server made,
    /// as this system's shells run it ([`PlatformRules::run_line`]): the pane ends when the
    /// agent does. `exe` passes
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
        self.home.agent_shell(Some(path))?;
        let typed = self.home.rules.run_line(path, tail).map_err(refused)?;
        self.owns(pane_id)?;
        let made = lock(&self.live_panes).get(pane_id).cloned();
        let Some(made) = made else {
            return Err(refused(format!("pane `{pane_id}` is not a lane's")));
        };
        let same = made
            .agent
            .as_deref()
            .is_some_and(|a| self.home.rules.same_path(a, path));
        if !same {
            return Err(refused(format!(
                "pane `{pane_id}` was not made for the agent {path}"
            )));
        }
        // The gate again: a live pane may have opened in the worktree since the create.
        let facts = self.home.scope.gate.check(self.home.rules, &made.cwd)?;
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

    /// Type one chunk of a bracketed paste ([`keitora_term::stream::herdr_paste::paste_chunks`]) into a pane this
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
    /// `\n`, at most [`keitora_term::stream::herdr_paste::PASTE_TEXT_MAX`] bytes), through the server's own agent
    /// prompt: refused unless the agent is idle and the pane's foreground program, bracketed
    /// as the agent asked for, a multi-line prompt refused while bracketed paste is off,
    /// then Enter. The text goes on the call's stdin, never its command line, and its label
    /// names the pane and the size only.
    pub fn agent_prompt(&self, pane_id: &str, text: &str) -> Result<(), ServerError> {
        self.owns(pane_id)?;
        if text.trim().is_empty()
            || text.len() > keitora_term::stream::herdr_paste::PASTE_TEXT_MAX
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
            Run::Running(Held::Detached { id, .. }) => self
                .ops
                .exit_waiter(*id)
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

#[cfg(target_os = "macos")]
pub use crate::server::mac::MacServerOps as RealServerOps;
#[cfg(windows)]
pub use real::RealServerOps;

#[cfg(windows)]
mod real {
    use super::*;
    use crate::migrate::files::replace_private;
    use crate::server::herdr::run_bounded;
    use crate::server::isolation::{pipe_server_pid, ExitWaiter, IsolationOs, Peer, RealOs};

    /// The Windows server ops: the isolated protocol's OS calls.
    pub struct RealServerOps;

    impl ServerOps for RealServerOps {
        fn endpoint_probe(&self, name: &str) -> EndpointProbe {
            RealOs.pipe_probe(name)
        }

        fn endpoint_peer(&self, name: &str) -> Option<Peer> {
            pipe_server_pid(name).map(|pid| Peer { pid, uid: None })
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

        /// Make `path`'s folder, then [`replace_private`] it: `path` is never left
        /// half-written.
        fn replace_file(&self, path: &Path, text: &str) -> io::Result<()> {
            if let Some(parent) = path.parent() {
                std::fs::create_dir_all(parent)?;
            }
            replace_private(path, text.as_bytes(), false)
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

        fn spawn_kill_on_close(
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

        fn kill(&self, id: ProcessId, image: &Path) -> io::Result<()> {
            RealOs.kill_pid(id.pid, &normalize_path(&image.to_string_lossy()))
        }

        fn exit_waiter(&self, id: ProcessId) -> io::Result<ExitWaiter> {
            let pid = id.pid;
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

// The fixtures are Windows paths, which a Unix `Path` doesn't split, so these tests run on
// Windows only. `mac_tests` holds the twins with a Mac's rules over POSIX fixtures and a fake
// system: they run on every Unix, Linux included.
#[cfg(all(test, windows))]
pub(crate) mod tests;

#[cfg(all(test, unix))]
pub(crate) mod mac_tests;

#[cfg(test)]
pub(crate) mod test_support;

#[cfg(test)]
mod rules_tests;
