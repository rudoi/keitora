//! The Run settings: one value, resolved once in `main`, that every path, home, server
//! name and knob of a run comes from. A run is isolated by giving it different settings
//! (a `--home` root, or one flag per path), never by a mode.
//!
//! [`resolve`] reads the process environment through a [`ProcessEnv`] snapshot and the OS
//! folders through [`OsDirs`]; [`resolve_with`] is its pure form. Each path is taken from,
//! in order: its own flag, the `--home` root's derived folder, its environment variable,
//! then the OS default. An uninstalled build (a `cargo run`, the harness) must be given its
//! homes: defaulting to the user's real ones is refused ([`RunError::NeedsHome`]). In a
//! guarded test build, a home that is or holds one of the user's real homes is refused too
//! ([`RunError::RealHome`]).

mod env;
pub mod env_names;
mod guard;
mod layout;
pub mod login_env;
mod resolve;
mod server;
pub mod tools;

use std::fmt;
use std::path::{Path, PathBuf};

pub use env::{parse_after_pid, OsDirs, ProcessEnv, SpawnEnv};
pub use guard::{real_homes, refuse_real_homes, Guard};
pub use layout::{DataLayout, SERVER_DIR};
pub use resolve::{resolve, resolve_with};
pub use server::{ServerLife, ServerSettings};
pub use tools::ToolEnv;

/// One value, resolved once in `main`, that every path, home, server name and knob comes from.
#[derive(Clone, Debug, Default)]
pub struct RunSettings {
    /// `None`: a Demo-world run (no homes, no persistence, no server, no panes).
    pub homes: Option<Homes>,
    /// The environment child processes inherit, captured once (never looked up for settings).
    pub spawn_env: SpawnEnv,
    pub knobs: Knobs,
    /// The app's version ([`RunArgs::app_version`]): what its status writer row says.
    pub app_version: &'static str,
}

impl RunSettings {
    /// A run with no homes, no inherited environment and no knobs.
    pub fn demo() -> RunSettings {
        RunSettings::default()
    }

    /// A run with no homes that still takes its knobs and child environment from `env`
    /// (a screenshot, perf or demo run, which keeps its log filter and accessibility
    /// switches).
    pub fn without_homes(env: &ProcessEnv) -> RunSettings {
        RunSettings {
            homes: None,
            spawn_env: env.spawn_env(),
            knobs: Knobs::from_env(&|k| env.get(k)),
            app_version: "",
        }
    }

    /// Where this run finds its tools ([`ToolEnv`]): its children's environment and its
    /// user's profile. `None` for a run without homes. Each call builds a new value with its
    /// own login-shell answer, so a run builds it once (its home's host) and shares clones.
    pub fn tool_env(&self) -> Option<ToolEnv> {
        self.homes
            .as_ref()
            .map(|h| ToolEnv::new(&self.spawn_env, &h.user))
    }
}

/// Every folder a run with homes reads and writes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Homes {
    /// status.db and the hook log; `~/.keitora` by default.
    pub keitora_home: PathBuf,
    /// The OS-config base; the registry is [`Homes::registry`].
    pub config_home: PathBuf,
    /// The app's data folder (state files, `live-herdr`, `drive-claims.txt`).
    pub data_dir: PathBuf,
    /// The OS local app-data base (the managed CLI copy, the first run's import
    /// sources); `None` under a `--home` root.
    pub os_local_data: Option<PathBuf>,
    pub user: UserDirs,
    pub herdr: HerdrSettings,
    pub agents: AgentDiscovery,
    pub pane_env: PaneEnv,
    /// How long the terminal server lives (`KEITORA_SERVER_LIFE`; detached by default).
    pub server_life: ServerLife,
    /// Whether the activity engine may scan the process list for running builds; off
    /// under a `--home` root.
    pub scan_processes: bool,
    /// Whether the first start carries over the desktop app's data; on by default only on
    /// the user's own home (every path the OS default).
    pub first_run_import: bool,
    /// Whether this run leaves OS notifications and the taskbar badge to another Keitora
    /// that may post and count for the same hook rows; on by default only on the user's own
    /// home.
    pub defer_attention: bool,
    /// The OS local app-data base the user's managed CLI copy lives under; set by default
    /// only on the user's own home, so a run on a given home never touches that copy.
    pub managed_cli_base: Option<PathBuf>,
    /// Whether the app says so when the keitora CLI the session hooks use isn't on `PATH`;
    /// on by default only on the user's own home.
    pub cli_notice: bool,
    origins: Origins,
}

impl Homes {
    /// The registry: `<config_home>/keitora/keitora.toml`.
    pub fn registry(&self) -> PathBuf {
        self.config_home.join("keitora").join("keitora.toml")
    }

    /// The status database: `<keitora_home>/status.db`.
    pub fn status_db(&self) -> PathBuf {
        self.keitora_home.join("status.db")
    }

    /// The roots project resolution expands `~` under: this run's Keitora home, config
    /// home and user profile, so a file-less project's `~/.keitora/<name>` lands in this
    /// run's Keitora home.
    pub fn path_roots(&self) -> keitora_tasks::PathRoots {
        keitora_tasks::PathRoots::new(
            self.keitora_home.clone(),
            self.config_home.clone(),
            self.user.home.clone(),
        )
    }

    /// Whether the data folder was given (a flag, `--home` or its environment variable)
    /// rather than defaulted.
    pub fn data_dir_is_explicit(&self) -> bool {
        self.origins.data_dir
    }
}

/// The user's profile and the agent CLIs' folders in it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UserDirs {
    /// The profile root.
    pub home: PathBuf,
    /// `CLAUDE_CONFIG_DIR`, else `<home>/.claude`.
    pub claude_config: PathBuf,
    /// `CODEX_HOME`, else `<home>/.codex`.
    pub codex_home: PathBuf,
    /// `ANTIGRAVITY_CLI_CONFIG_DIR`; `None` is the CLI's default under `home`.
    pub antigravity_config: Option<PathBuf>,
    /// `<os_local_data>/UnrealBuildTool/Log.txt`; `None` under a `--home` root.
    pub ubt_log: Option<PathBuf>,
}

impl UserDirs {
    /// Where Claude keeps its transcripts: `<claude_config>/projects`.
    pub fn claude_projects(&self) -> PathBuf {
        self.claude_config.join("projects")
    }

    /// Antigravity's state folder under the profile.
    pub fn agy_state_dir(&self) -> PathBuf {
        tools::agy_state_dir(&self.home)
    }
}

/// The herdr binaries and the server's home.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HerdrSettings {
    /// The keitora-herdr build to run (`--herdr-bin`); `None` is the bundled build beside
    /// the exe.
    pub bin: Option<PathBuf>,
    /// `KEITORA_HERDR_BIN`: the user's own stock herdr (deps and the read-only live
    /// client); never the server's binary.
    pub stock_bin: Option<PathBuf>,
    /// The server's home: `<data_dir>/live-herdr/herdr` by default, `<root>/herdr` under a
    /// `--home` root.
    pub home: PathBuf,
    /// `None`: derived from `home` by the server's owner.
    pub api_socket: Option<PathBuf>,
    /// `None`: derived from the API socket.
    pub client_socket: Option<PathBuf>,
}

/// Where the agent CLIs are found.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum AgentDiscovery {
    /// The machine's own discovery (PATH and the well-known install folders).
    Machine,
    /// Only this folder, which holds `claude`, `codex` and `agy`; never a fallback.
    Only(PathBuf),
}

/// Where a pane's environment comes from: the stock rule (the server lays the user's
/// registry environment over it) or this process's.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PaneEnv {
    Stock,
    Process,
}

impl PaneEnv {
    /// `stock` or `process`.
    pub fn parse(s: &str) -> Option<PaneEnv> {
        match s.trim() {
            "stock" => Some(PaneEnv::Stock),
            "process" => Some(PaneEnv::Process),
            _ => None,
        }
    }
}

/// The run's knobs, as raw strings: their parse functions live with their readers.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Knobs {
    pub log_filter: Option<String>,
    pub log_style: Option<String>,
    /// The `--update-url` flag still wins over it.
    pub update_url: Option<String>,
    pub reduced_motion: Option<String>,
    pub marquee: Option<String>,
    /// The accessibility kill switch.
    pub a11y: Option<String>,
    /// The copy a relaunched app waits out.
    pub after_pid: Option<u32>,
    /// `KEITORA_HERDR_NO_INTEGRATION` is set.
    pub no_agent_integration: bool,
}

impl Knobs {
    /// The knobs from the environment `env`.
    pub fn from_env(env: &dyn Fn(&str) -> Option<std::ffi::OsString>) -> Knobs {
        let text = |k: &str| env(k).and_then(|v| v.into_string().ok());
        Knobs {
            log_filter: text(env_names::LOG),
            log_style: text(env_names::LOG_STYLE),
            update_url: text(env_names::UPDATE_URL),
            reduced_motion: text(env_names::REDUCED_MOTION),
            marquee: text(env_names::MARQUEE),
            a11y: text(env_names::A11Y),
            after_pid: parse_after_pid(env(env_names::AFTER_PID).as_deref(), std::process::id()),
            no_agent_integration: env(env_names::NO_AGENT_INTEGRATION).is_some(),
        }
    }
}

/// A run's flags, filled by the app's command line (this crate has no clap).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct RunArgs {
    /// `--home ROOT`: every path under one folder.
    pub home_root: Option<PathBuf>,
    pub keitora_home: Option<PathBuf>,
    pub config_home: Option<PathBuf>,
    pub data_dir: Option<PathBuf>,
    pub user_home: Option<PathBuf>,
    pub herdr_home: Option<PathBuf>,
    pub herdr_bin: Option<PathBuf>,
    pub agents: Option<AgentDiscovery>,
    pub pane_env: Option<PaneEnv>,
    /// The installed build ([`installed_build`]): only it may default to the real homes.
    pub installed: bool,
    /// The identity's data folder name.
    pub data_dir_name: &'static str,
    /// The app's version (its crate's), carried to [`RunSettings::app_version`].
    pub app_version: &'static str,
}

/// Which paths came from a flag, `--home` or an environment override (`true`) rather than
/// the OS default.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct Origins {
    keitora_home: bool,
    config_home: bool,
    data_dir: bool,
    user_home: bool,
    herdr_home: bool,
}

impl Origins {
    /// The paths that were defaulted.
    fn defaulted(self) -> Vec<HomePath> {
        [
            (self.keitora_home, HomePath::KEITORA_HOME),
            (self.config_home, HomePath::CONFIG_HOME),
            (self.data_dir, HomePath::DATA_DIR),
            (self.user_home, HomePath::USER_HOME),
            (self.herdr_home, HomePath::HERDR_HOME),
        ]
        .into_iter()
        .filter(|(explicit, _)| !explicit)
        .map(|(_, path)| path)
        .collect()
    }
}

/// One of the paths a run with homes must have: its flag, what it is, and its environment
/// variable when it has one.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct HomePath {
    pub flag: &'static str,
    pub what: &'static str,
    pub var: Option<&'static str>,
}

impl HomePath {
    pub const KEITORA_HOME: HomePath = HomePath {
        flag: "--keitora-home",
        what: "the Keitora home",
        var: Some(env_names::KEITORA_HOME),
    };
    pub const CONFIG_HOME: HomePath = HomePath {
        flag: "--config-home",
        what: "the config home",
        var: Some(env_names::CONFIG_HOME),
    };
    pub const DATA_DIR: HomePath = HomePath {
        flag: "--data-dir",
        what: "the data folder",
        var: Some(env_names::DATA_DIR),
    };
    pub const USER_HOME: HomePath = HomePath {
        flag: "--user-home",
        what: "the user home",
        var: Some(env_names::USER_HOME),
    };
    pub const HERDR_HOME: HomePath = HomePath {
        flag: "--herdr-home",
        what: "the herdr home",
        var: None,
    };
}

/// How a defaulted path reads in [`RunError::NeedsHome`]'s message.
impl fmt::Display for HomePath {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let HomePath { flag, what, var } = self;
        match var {
            Some(var) => write!(f, "{what} ({flag} or {var})"),
            None => write!(f, "{what} ({flag})"),
        }
    }
}

/// Why the Run settings could not be resolved.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RunError {
    /// An uninstalled build was not given these homes.
    NeedsHome { defaulted: Vec<HomePath> },
    /// The data folder's environment variable named a relative path.
    RelativeDataDir(PathBuf),
    /// `KEITORA_PANE_ENV` is neither `stock` nor `process`.
    BadPaneEnv(String),
    /// `KEITORA_SERVER_LIFE` is neither `detached` nor `kill-on-close`.
    BadServerLife(String),
    /// A guarded test build was pointed at (or around) one of the user's real homes.
    RealHome { path: PathBuf, home: PathBuf },
    /// The OS has no default for this path, and none was given.
    NoDefault(&'static str),
}

impl fmt::Display for RunError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            RunError::NeedsHome { defaulted } => write!(
                f,
                "a development build needs its own home and would default to your real one \
                 for: {}. Pass --home <dir> (every path under one folder), or give each of \
                 those paths; scripts/test-home.ps1 makes a Test home and launches on it",
                defaulted
                    .iter()
                    .map(HomePath::to_string)
                    .collect::<Vec<_>>()
                    .join(", ")
            ),
            RunError::RelativeDataDir(p) => write!(
                f,
                "{} must be an absolute path, got {}",
                env_names::DATA_DIR,
                p.display()
            ),
            RunError::BadPaneEnv(v) => write!(
                f,
                "{} must be `stock` or `process`, got {v:?}",
                env_names::PANE_ENV
            ),
            RunError::BadServerLife(v) => write!(
                f,
                "{} must be `detached` or `kill-on-close`, got {v:?}",
                env_names::SERVER_LIFE
            ),
            RunError::RealHome { path, home } => write!(
                f,
                "a test build was given {}, which overlaps the real home {}",
                path.display(),
                home.display()
            ),
            RunError::NoDefault(what) => {
                write!(
                    f,
                    "this machine has no default for {what}: pass it, or --home <dir>"
                )
            }
        }
    }
}

impl std::error::Error for RunError {}

/// Whether the executable `current_exe` is the installed build: a release build with the
/// bundled keitora-herdr beside it (never a `cargo run` or the harness).
pub fn installed_build(current_exe: Option<&Path>) -> bool {
    !cfg!(debug_assertions)
        && current_exe
            .and_then(crate::herdr_bundle::bundled_herdr_dir)
            .is_some()
}

#[cfg(test)]
mod tests;
