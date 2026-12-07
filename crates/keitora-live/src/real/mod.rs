//! [`Live`]: the app's Surfaces over Keitora's backend core, all on one executor
//! ([`Exec`]).
//!
//! Projects, worktrees, sessions, activity, the board's tasks and the diff view are real:
//! every registry read and write goes through the [`Home`]'s own registry file (never the
//! process-wide one), on one worker thread (the session poll queues its ticks there too).
//! Sessions are the hook rows in each project's task DB, read-only. Without a session host
//! they are marked stale (nothing confirms them live) and the herdr server's status says it
//! never started; on the home with a host the home's own server runs them, and its
//! sessions are laid over the rows (see [`crate::sessions`]). Tasks are read read-only and
//! written only inside the home (see [`crate::tasks`]); the diff view runs over the core
//! diff engine (see [`crate::diff`]). Surfaces not backed yet answer at skeleton depth:
//! list reads that are polled or re-read on events answer empty, status reads and actions
//! answer `Unavailable`.
//!
//! Changes reach the rail through the core's [`EmitSink`] seam: the backend core emits
//! payload-free events, and [`State`]'s sink turns them into [`Event`]s,
//! re-reading what an event carries.

use std::ffi::OsString;
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{mpsc, Arc, Mutex, Weak};

use futures::channel::mpsc::UnboundedSender;
use futures::channel::oneshot;
use futures::future::{self, FutureExt};
use keitora_core::activity::progress::procs::{SysinfoProbe, UbtProbe, UnavailableProbe};
use keitora_core::activity::progress::UbtEngine;
use keitora_core::activity::{
    enumerate_worktrees_in, ActivityEngine, WorktreeActivity as CoreActivity, WtRef,
};
use keitora_core::locks::lock;
use keitora_core::perf::attribute::WorktreeRoot;
use keitora_core::perf::{NoSource, PerfShared, WorktreesFn, SNAPSHOT_EVENT};
use keitora_core::projects::sessions::{reconciled_sessions_in, HookRows};
use keitora_core::projects::stores::ReadStores;
use keitora_core::projects::{self, registry, SessionSource};
use keitora_core::recovery::machine::{Phase, RecoveryParams};
use keitora_core::run::DataLayout;
use keitora_core::session::SessionKey;
use keitora_core::status::transcripts::{AgentTranscripts, TranscriptDirs};
use keitora_core::status::turns::TranscriptSource;
use keitora_core::transfer::registry::TransferRegistry;
use keitora_core::transfer::{CodexLauncher, PaneControl};
use keitora_core::EmitSink;
use keitora_probe_counters::{Counter, Gauge, Global, Hist, Probe};
use keitora_surfaces::{
    BackendError, BackendFuture, Event, Keitora, ProjectOverview, Updates, WorktreeInfo,
    WorktreeSession as ModelSession,
};
use keitora_tasks::{LocalStore, PathRoots, ProjectConfig, UserConfig, WorktreeSession};
use serde::de::DeserializeOwned;
use serde::Serialize;

use crate::diff;
use crate::flows::drive::{self as flow_drive, NoPaneReader, PaneReader};
use crate::flows::guard::{
    FlowGuard, LiveFlows, LIVE_CHILD_VARS, LIVE_SYSTEM_VARS, NPM_PREFIX_VARS,
};
use crate::flows::{FlowParts, Holds, NoPanes};
use crate::health::HealthParts;
use crate::hooks::HookParts;
use crate::opener::Opener;
use crate::registry_view::RegistryView;
use crate::server::herdr::lookup;
use crate::sessions::pane_io::{SessionPanes, SessionReader};
use crate::sessions::recovery::{GpuiExecutor, Recovery, WorkerLink};
use crate::sessions::{HostParts, LiveLane, SessionPaths, SessionTuning, Sessions};
use crate::settings::{Discover, Discovery, SettingsParts, Tools};

/// Where the real backend's registry lives, and what a shell it starts is told.
#[derive(Clone, Debug)]
pub struct Home {
    registry: PathBuf,
    /// The roots the registry's projects resolve `~` under: the Run settings' Keitora
    /// home, config home and user profile.
    roots: PathRoots,
    shell_env: Vec<(&'static str, OsString)>,
    /// The Unreal Build Tool log the activity engine tails.
    ubt_log: Option<PathBuf>,
    /// Whether the activity engine may scan the process list for running builds.
    scan_processes: bool,
    /// Where the settings calls find the agent CLIs, herdr and the user's home.
    tools: Tools,
    /// Where the sessions keep their flags and which shell lanes they run; `None` on a home
    /// that never gets a session host.
    sessions: Option<SessionPaths>,
    /// The home's own `status.db`: read to tell whether a Keitora app holds it, and written
    /// by the app serving it ([`Home::status_target`]).
    live_status_db: Option<PathBuf>,
    /// This app's own writer instance in `live_status_db`, once its status link holds a
    /// lease there: a lease of its own is no other app ([`Home::live_requests_open`]).
    status_owner: Arc<Mutex<Option<String>>>,
    /// On the real-projects home, the user's Claude projects folder its turn engine reads
    /// replies from ([`Home::transcript_dirs`]).
    transcript_claude_projects: Option<PathBuf>,
    /// What the Run settings say about the machine this home runs on.
    host: HostEnv,
    /// The frozen paths under the run's data folder.
    data: DataLayout,
}

/// What a home takes from the Run settings about the machine it runs on: the environment
/// the app's children inherit, the host's own agent folders and the agent-integration
/// knob. A home is built with it ([`Home::new`] from the settings); nothing in the backend
/// reads the process environment.
#[derive(Clone, Debug)]
pub struct HostEnv {
    /// What the app's children inherit (its `PATH`, `SystemRoot` and the names to strip).
    pub spawn: keitora_core::run::SpawnEnv,
    /// Search the login shell's `PATH` for the `keitora` command (macOS and Linux, the
    /// machine's own discovery only).
    pub login_shell_path: bool,
    /// The user's home, as the Run settings name it.
    pub user_home: Option<PathBuf>,
    /// The host's Antigravity config folder (`ANTIGRAVITY_CLI_CONFIG_DIR`); never a
    /// home's.
    pub antigravity_config: Option<PathBuf>,
    /// No agent integration (hooks) is written.
    pub no_agent_integration: bool,
    /// The OS local app-data base the user's managed CLI copy lives under
    /// ([`keitora_core::run::Homes::managed_cli_base`]).
    pub managed_cli_base: Option<PathBuf>,
    /// The app's version, which its status writer row carries.
    pub app_version: &'static str,
    /// Where the run finds its tools ([`keitora_core::run::RunSettings::tool_env`]): one
    /// value for the whole host, so the login shell is asked once. `None`: no run's.
    pub tools: Option<keitora_core::run::ToolEnv>,
}

impl HostEnv {
    /// The host as the Run settings `settings` describe it.
    pub fn from_settings(settings: &keitora_core::run::RunSettings) -> HostEnv {
        let homes = settings.homes.as_ref();
        HostEnv {
            tools: settings.tool_env(),
            spawn: settings.spawn_env.clone(),
            login_shell_path: homes.is_some_and(machine_discovery),
            user_home: homes.map(|h| h.user.home.clone()),
            antigravity_config: homes.and_then(|h| h.user.antigravity_config.clone()),
            no_agent_integration: settings.knobs.no_agent_integration,
            managed_cli_base: homes.and_then(|h| h.managed_cli_base.clone()),
            app_version: settings.app_version,
        }
    }
}

#[cfg(any(test, feature = "test-support"))]
impl HostEnv {
    /// A test's host: its children inherit the test process's own environment; no user
    /// folders and no knobs.
    #[allow(clippy::disallowed_methods)] // a test's backend inherits the test's own environment
    pub(crate) fn for_tests() -> HostEnv {
        HostEnv {
            spawn: keitora_core::run::SpawnEnv::new(std::env::vars_os().collect()),
            login_shell_path: false,
            user_home: None,
            antigravity_config: None,
            no_agent_integration: false,
            managed_cli_base: None,
            app_version: "",
            tools: None,
        }
    }
}

impl HostEnv {
    /// The tools whose login shell's `PATH` finds the `keitora` command, when this host
    /// asks it ([`HostEnv::login_shell_path`]).
    pub(crate) fn login_tools(&self) -> Option<&keitora_core::run::ToolEnv> {
        self.tools.as_ref().filter(|_| self.login_shell_path)
    }
}
/// A home's shell lanes as the app builds their terminal server ([`Home::server_lanes`]).
#[derive(Clone, Debug)]
pub struct ServerLanes {
    pub lanes: Vec<LiveLane>,
    /// What every pane carries besides the server's `PATH`.
    pub pane_vars: Vec<(&'static str, OsString)>,
    /// The sessions' flag folder (the backend's own).
    pub herdr_home: PathBuf,
    /// The registry's pinned herdr, which the live gate's read-only client runs as.
    pub herdr_pin: Option<PathBuf>,
    /// The home's tools when they ask the login shell ([`HostEnv::login_tools`]): a Mac
    /// server takes its `PATH` from their one answer instead of asking the shell again.
    pub login_tools: Option<keitora_core::run::ToolEnv>,
}

/// What a pane runs in its foreground besides its shell ([`State::pane_foreground`]).
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Foreground {
    /// Nothing: a bare shell.
    Bare,
    /// The worktree's agent CLI.
    Agent,
    /// Another program (its image).
    Other(String),
    /// The pane's processes couldn't be told apart.
    Unknown,
}

/// Where a home's app publishes its status, the home's own `status.db` (recreated when it is
/// unusable and no live writer holds it): built only by [`Home::status_target`].
pub(crate) struct StatusTarget {
    /// The status file.
    pub(crate) db: PathBuf,
    /// The version the writer row carries: the app's.
    pub(crate) version: String,
}

#[cfg(test)]
impl StatusTarget {
    /// The status file `db`, written by a test's app.
    pub(crate) fn at(db: PathBuf) -> StatusTarget {
        StatusTarget {
            db,
            version: "0.0.0-test".into(),
        }
    }
}

impl Home {
    /// The home the Run settings `settings` name: their registry, written through the
    /// registry funnel, a shell lane in every registered worktree on disk on the settings'
    /// server home, the agents found where the settings say, and the frozen data layout under
    /// their data folder. A demo run (no homes) has none.
    pub fn new(settings: &keitora_core::run::RunSettings) -> Result<Home, String> {
        let homes = settings
            .homes
            .as_ref()
            .ok_or("a run without homes has no home to open")?;
        let host = HostEnv::from_settings(settings);
        let dirs = LiveDirs::from_settings(homes, &host);
        let mut home = Home::on_dirs(homes.registry(), dirs, &homes.data_dir, host)?;
        home.scan_processes = homes.scan_processes;
        home.tools.herdr_bin = homes.herdr.bin.clone();
        if let Some(paths) = home.sessions.as_mut() {
            paths.herdr_home = homes.herdr.home.clone();
        }
        Ok(home)
    }

    /// Where this home's app publishes its status: the home's own `status.db`, on real
    /// projects. `None` on any other home, or one with no status file path.
    pub(crate) fn status_target(&self) -> Option<StatusTarget> {
        if !self.real_projects() {
            return None;
        }
        Some(StatusTarget {
            db: self.live_status_db.clone()?,
            version: self.host.app_version.to_string(),
        })
    }

    /// Record this app's own writer instance once its status link holds the user's file.
    pub(crate) fn set_status_owner(&self, instance_id: &str) {
        *keitora_core::locks::lock(&self.status_owner) = Some(instance_id.to_string());
    }

    /// This home on the machine `host` describes instead (a test's other app version).
    #[cfg(test)]
    pub(crate) fn with_host(mut self, host: HostEnv) -> Home {
        self.host = host;
        self
    }

    /// What the Run settings say about the machine this home runs on.
    pub(crate) fn host(&self) -> &HostEnv {
        &self.host
    }

    /// The home over the registry at `registry` and the folders `dirs`, its data under
    /// `data_dir`, on the machine `host` describes (its children inherit `host`'s
    /// environment): the registry whole (written through [`State::registry_for_write`]), the
    /// task DBs, the process scan and UBT tail, and a shell lane in every registered
    /// worktree on disk (resolved read only, up front), each pane carrying
    /// [`real_pane_vars`] besides its `PATH`. [`Home::new`] builds every home through it;
    /// tests give their own folders.
    ///
    /// Claude's transcripts are observed in the Claude projects folder `dirs` name
    /// ([`live_claude_projects`]); the turn engine reads replies from the same folder
    /// ([`Home::transcript_dirs`]).
    pub(crate) fn on_dirs(
        registry: PathBuf,
        dirs: LiveDirs,
        data_dir: &Path,
        host: HostEnv,
    ) -> Result<Home, String> {
        let user = UserConfig::load_from(&registry).map_err(|e| e.to_string())?;
        let roots = dirs
            .roots
            .clone()
            .unwrap_or_else(|| crate::registry_view::roots_beside(&registry));
        // A worktree that isn't on disk has no lane; the rail still shows it.
        let lanes: Vec<LiveLane> =
            worktree_dirs(&RegistryView::new(registry.clone(), roots.clone()), &user)
                .into_iter()
                .filter(|l| l.dir.is_dir())
                .collect();
        let panes = real_pane_vars(&user, &dirs, &roots);
        let herdr_pin = user.pty.herdr_bin.clone();
        let data = DataLayout::new(data_dir);
        let transcript_claude_projects = live_claude_projects(&dirs);
        let claude_projects = live_claude_projects(&dirs);
        let agy_brain = live_agy_brain(&dirs);
        Ok(Home {
            registry,
            roots,
            // A shell the app opens carries the Keitora homes the lanes' panes carry (never
            // the pane marker: it is no pane).
            shell_env: panes
                .iter()
                .filter(|(k, _)| {
                    [
                        keitora_tasks::KEITORA_HOME_ENV,
                        keitora_tasks::CONFIG_HOME_ENV,
                    ]
                    .contains(k)
                })
                .cloned()
                .collect(),
            ubt_log: dirs.ubt_log,
            scan_processes: true,
            tools: Tools {
                user_home: dirs.user_home,
                codex_home: dirs.codex_home,
                keitora_home: dirs.roots.as_ref().map(|r| r.keitora_home().to_path_buf()),
                herdr_bin: None,
                discover: dirs.agents_dir.map_or(Discovery::Machine, Discovery::Only),
                tool_env: dirs.tool_env,
            },
            sessions: Some(SessionPaths {
                herdr_home: data.herdr_home.clone(),
                shell_env: panes,
                lanes,
                claude_projects,
                agy_brain,
                herdr_pin,
            }),
            live_status_db: dirs.status_db,
            status_owner: Default::default(),
            transcript_claude_projects,
            host,
            data,
        })
    }

    /// The run's data folder.
    #[cfg(target_os = "macos")]
    pub(crate) fn data_dir(&self) -> Option<&Path> {
        self.data.root.parent()
    }

    /// Where this home's settings find the agent CLIs and the user's home.
    pub(crate) fn tools(&self) -> &Tools {
        &self.tools
    }

    /// Where this home's sessions keep their flags, and what kind they are.
    #[cfg(test)]
    pub(crate) fn session_paths(&self) -> Option<&SessionPaths> {
        self.sessions.as_ref()
    }

    /// What the app builds this home's terminal server from: its shell lanes, what each
    /// pane carries, the folder the sessions keep their flags in, and the registry's pinned
    /// herdr. `None` on a home without sessions.
    pub fn server_lanes(&self) -> Option<ServerLanes> {
        self.sessions.as_ref().map(|s| ServerLanes {
            lanes: s.lanes.clone(),
            pane_vars: s.shell_env.clone(),
            herdr_home: s.herdr_home.clone(),
            herdr_pin: s.herdr_pin.clone(),
            login_tools: self.host.login_tools().cloned(),
        })
    }

    /// This home with its agents' Claude transcripts observed in `dir` (a test's stand-in
    /// for a Claude home).
    #[cfg(test)]
    pub(crate) fn with_claude_projects(mut self, dir: PathBuf) -> Home {
        if let Some(paths) = self.sessions.as_mut() {
            paths.claude_projects = Some(dir);
        }
        self
    }

    /// Real projects with no lane yet (a fresh install, or no worktree on disk): no terminal
    /// server runs, and a lane added now opens at the next start.
    /// The lanes of this real-projects home (`None` on every other home).
    pub(crate) fn real_lanes(&self) -> Option<&[LiveLane]> {
        self.sessions.as_ref().map(|s| s.lanes.as_slice())
    }

    /// Whether project `key` has a lane on this real-projects home.
    pub(crate) fn has_lane(&self, key: &str) -> bool {
        self.real_lanes()
            .is_some_and(|l| l.iter().any(|lane| lane.key == key))
    }

    pub fn lanes_pending(&self) -> bool {
        self.real_lanes().is_some_and(<[LiveLane]>::is_empty)
    }

    /// A home with shell lanes (every home but a test's registry-only one).
    pub fn real_projects(&self) -> bool {
        self.sessions.is_some()
    }

    /// Codex's home for this home's agents: `CODEX_HOME` from `app_env`, else under the
    /// user's home.
    fn codex_home_in(&self, app_env: &[(String, OsString)]) -> Option<PathBuf> {
        self.tools.codex_home_with(lookup(app_env, "CODEX_HOME"))
    }

    /// Where the turn engine reads agent transcripts on this real-projects home: the user's
    /// Claude projects folder, Codex's home ([`Home::codex_home_in`], as
    /// [`Home::live_flows`] resolves it) and Antigravity's conversations. Read-only: the
    /// user's own agents write them. `None` on every other home.
    pub(crate) fn transcript_dirs(&self, app_env: &[(String, OsString)]) -> Option<TranscriptDirs> {
        if !self.real_projects() {
            return None;
        }
        Some(TranscriptDirs {
            claude_projects: self.transcript_claude_projects.clone(),
            codex_home: self.codex_home_in(app_env),
            agy_conversations: self
                .tools
                .user_home()
                .map(|h| keitora_core::run::tools::agy_state_dir(&h).join("conversations")),
        })
    }

    /// Whether the `keitora` CLI on PATH is this build's own, so a task DB it migrates locks
    /// no other CLI out. On Windows: this build owns the managed CLI copy. Elsewhere: this
    /// build ships a CLI, and the `keitora` the user's PATH finds is that very file (the
    /// installed link into the app), or there is none.
    pub(crate) fn owns_cli(&self) -> bool {
        if cfg!(windows) {
            return crate::managed_cli::CliParts::production(&self.host).is_some();
        }
        let Some(shipped) = crate::hooks::shipped_cli() else {
            return false;
        };
        let on_path = keitora_on_path(&self.host.spawn, self.host.login_tools());
        cli_is_shipped(on_path.as_deref(), &shipped)
    }

    /// Where a real-projects run records the drive requests it claimed (beside its shells'
    /// server, in its data folder); `None` without sessions.
    pub(crate) fn drive_claims_file(&self) -> Option<PathBuf> {
        self.sessions
            .as_ref()
            .map(|_| self.data.drive_claims.clone())
    }

    /// Whether drive and dispatch requests may be served on this real-projects home now: no
    /// other Keitora app holds the `status.db` (that app serves them then). Read again before
    /// each row is claimed or begun.
    pub(crate) fn live_requests_open(&self) -> bool {
        self.real_projects() && self.status_db_is_free_or_ours()
    }

    /// Whether no Keitora app holds the user's `status.db` now. It fails closed: true only when
    /// the file is missing, or has this build's schema with a stale writer (see
    /// [`keitora_tasks::no_live_writer`]), or held by this app's own status link; never
    /// without the file's path.
    pub(crate) fn status_db_is_free_or_ours(&self) -> bool {
        let own = keitora_core::locks::lock(&self.status_owner).clone();
        self.live_status_db.as_deref().is_some_and(|db| {
            keitora_tasks::no_live_writer(db, keitora_tasks::now_ms(), own.as_deref())
        })
    }

    /// What the transfer and switch may touch on this home's live lanes: only on real
    /// projects (agents launch there). The registry is
    /// the user's (written only through the narrow write), the Claude projects folder the one
    /// its lanes' agents are observed in, Codex's home `CODEX_HOME` from `app_env` (else
    /// `~\.codex`), the scratch folder `<data>\transfer` in the run's own data folder, and the
    /// forbidden folders the live launcher's. Judged by `rules`, the home's host's.
    pub(crate) fn live_flows(
        &self,
        app_env: Vec<(String, OsString)>,
        rules: &'static dyn crate::server::platform::PlatformRules,
    ) -> Option<LiveFlows> {
        let paths = self.sessions.as_ref()?;
        let transfer = self.data.transfer.clone();
        let codex_home = self.codex_home_in(&app_env);
        let exe = std::env::current_exe().ok();
        Some(LiveFlows::new(
            self.registry.clone(),
            paths.claude_projects.clone(),
            self.tools.user_home(),
            codex_home,
            transfer,
            live_agent_forbidden_of(self, rules.flavor(), exe.as_deref()),
            app_env,
            rules,
        ))
    }

    /// How this home's registry is read: whole, written through the registry funnel.
    pub(crate) fn view(&self) -> RegistryView {
        RegistryView::new(self.registry.clone(), self.roots.clone())
    }
}

/// What a home's pane carries: the pane marker,
/// the `keitora` CLI (the registry's `[cli].path` override, else `dirs`' one on `PATH`) when
/// one resolved, and the Keitora homes the Run settings name in `dirs` (the server drops
/// every inherited `KEITORA_*`).
fn real_pane_vars(
    user: &UserConfig,
    dirs: &LiveDirs,
    roots: &PathRoots,
) -> Vec<(&'static str, OsString)> {
    let mut vars: Vec<(&'static str, OsString)> = vec![("KEITORA_PANE", "1".into())];
    let bin = keitora_tasks::resolve_keitora_path(None, user, roots)
        .map(PathBuf::from)
        .or_else(|| dirs.keitora_on_path.clone());
    if let Some(bin) = bin {
        vars.push(("KEITORA_BIN", bin.into_os_string()));
    }
    if let Some(given) = &dirs.roots {
        vars.push((
            keitora_tasks::KEITORA_HOME_ENV,
            given.keitora_home().as_os_str().to_owned(),
        ));
        vars.push((
            keitora_tasks::CONFIG_HOME_ENV,
            given.config_home().as_os_str().to_owned(),
        ));
    }
    vars
}

/// Every registered worktree, with its project key and folder, from one read of each
/// project's config as `view` resolves it ([`RegistryView::resolve`]): a project whose
/// config can't be read, or a worktree that can't be resolved, has none.
fn worktree_dirs(view: &RegistryView, user: &UserConfig) -> Vec<LiveLane> {
    let mut out = Vec::new();
    for (key, pref) in &user.projects {
        let Ok(config) = view.resolve(pref) else {
            continue;
        };
        for wt in config.worktrees() {
            if let Ok(dir) = keitora_core::projects::open::configured_worktree_path(&config, &wt) {
                out.push(LiveLane {
                    key: key.clone(),
                    worktree: wt,
                    dir,
                });
            }
        }
    }
    out
}

/// The user's live folders a live home reads besides the registry: the UBT log it tails and
/// the user home its tool discovery looks in. [`LiveDirs::from_settings`] takes them from the
/// Run settings; tests give none.
#[derive(Clone, Debug, Default)]
pub struct LiveDirs {
    pub ubt_log: Option<PathBuf>,
    pub user_home: Option<PathBuf>,
    /// The `keitora` CLI on the user's `PATH`, for real projects' panes.
    pub keitora_on_path: Option<PathBuf>,
    /// The user's own `status.db`, which their Keitora app writes while it runs.
    pub status_db: Option<PathBuf>,
    /// Claude's `CLAUDE_CONFIG_DIR`, where it keeps its settings and transcripts instead of
    /// `~/.claude` (the Run settings' Claude config folder).
    pub claude_config_dir: Option<OsString>,
    /// Codex's home; `None`: `CODEX_HOME`, else under the user's home.
    pub codex_home: Option<PathBuf>,
    /// The one folder the agent CLIs are found in; `None`: the machine's discovery.
    pub agents_dir: Option<PathBuf>,
    /// The Run settings' roots: registered projects resolve `~` under them, and a
    /// real-projects pane carries their Keitora home and config home so the `keitora` CLI
    /// in it reads the same registry and task store as this app. `None` (a test's home):
    /// folders beside the registry ([`crate::registry_view::roots_beside`]), and the panes
    /// carry no homes.
    pub roots: Option<PathRoots>,
    /// Where machine discovery finds the agent CLIs; `None`: nowhere.
    pub tool_env: Option<keitora_core::run::ToolEnv>,
}

/// The Claude projects folder a live lane's agents keep their transcripts in:
/// `<CLAUDE_CONFIG_DIR>\projects`, else `<user home>\.claude\projects`; `None` when
/// neither is known.
pub(crate) fn live_claude_projects(dirs: &LiveDirs) -> Option<PathBuf> {
    keitora_core::transfer::transcript::claude_projects_dir_from(
        dirs.claude_config_dir.clone(),
        dirs.user_home.clone(),
    )
    .ok()
}

/// Antigravity's `brain` folder for a live lane's agents (one folder per conversation):
/// `<user home>\.gemini\antigravity-cli\brain`; `None` when the user's home isn't known.
pub(crate) fn live_agy_brain(dirs: &LiveDirs) -> Option<PathBuf> {
    let home = dirs.user_home.as_deref()?;
    Some(keitora_core::run::tools::agy_state_dir(home).join("brain"))
}

/// Where the turn engine on `home` reads a hook-less turn's reply: the agents' own
/// transcripts ([`AgentTranscripts`]) on a real-projects home, resolving a lane's worktree
/// through `state`'s registry (weakly: once the backend is gone, a lookup misses). `None`
/// on every other home, whose engine keeps its default,
/// [`NoTranscript`](keitora_core::status::turns::NoTranscript)
/// (`TurnEngine::new`).
pub(crate) fn transcript_source(
    home: &Home,
    state: &Arc<State>,
    app_env: &[(String, OsString)],
) -> Option<Arc<dyn TranscriptSource>> {
    let dirs = home.transcript_dirs(app_env)?;
    let weak = Arc::downgrade(state);
    Some(Arc::new(AgentTranscripts::new(
        dirs,
        Box::new(move |key| weak.upgrade()?.worktree_dir(&key.project, &key.worktree)),
    )))
}

/// Who launches agents on `home`'s live lanes: the user's own CLI
/// ([`RealCliLauncher`](crate::sessions::launcher::RealCliLauncher)) on real projects, found
/// where the home finds tools and never in the run's data folder (which holds
/// the live server), the app's own folder or the user's Keitora and herdr homes, its
/// agents vetted by `flavor`'s rules (its host's); else, with no host (`None`) or no
/// sessions, nobody ([`Unlaunchable`](crate::sessions::launcher::Unlaunchable)).
pub(crate) fn live_launcher(
    home: &Home,
    flavor: Option<crate::server::agent::Flavor>,
) -> Arc<dyn crate::sessions::launcher::LiveAgentLauncher> {
    use crate::sessions::launcher::{RealCliLauncher, Unlaunchable};
    let Some(flavor) = flavor.filter(|_| home.sessions.is_some()) else {
        return Arc::new(Unlaunchable);
    };
    let exe = std::env::current_exe().ok();
    let forbidden = live_agent_forbidden_of(home, flavor, exe.as_deref());
    let discover = home.tools.discover();
    Arc::new(RealCliLauncher::new(
        Arc::new(move |cli| discover(cli).map(PathBuf::from)),
        forbidden,
        flavor,
    ))
}

/// The folders no live agent of `home` may lie in, for the app
/// running as `exe`: the terminal server's own set
/// ([`crate::server::agent::live_agent_forbidden`]) over the run's data folder
/// (`<data>\live-herdr\herdr` is the server's home), the herdr bundled beside the app, the
/// app's folder and the user's home, by `flavor`'s rules.
pub(crate) fn live_agent_forbidden_of(
    home: &Home,
    flavor: crate::server::agent::Flavor,
    exe: Option<&Path>,
) -> Vec<PathBuf> {
    let Some(data_dir) = home.data.root.parent() else {
        return Vec::new();
    };
    let herdr_bin = keitora_core::herdr_bundle::bundled_or_pinned(None, exe);
    crate::server::agent::live_agent_forbidden(
        flavor,
        data_dir,
        herdr_bin.as_deref(),
        exe.and_then(Path::parent),
        home.tools.user_home().as_deref(),
    )
}

impl LiveDirs {
    /// The folders the Run settings' `homes` name, with the tools and the `keitora` CLI on
    /// the children's `PATH` of `host` (on macOS and Linux, the login shell's).
    pub fn from_settings(homes: &keitora_core::run::Homes, host: &HostEnv) -> LiveDirs {
        LiveDirs {
            ubt_log: homes.user.ubt_log.clone(),
            user_home: Some(homes.user.home.clone()),
            keitora_on_path: crate::hooks::ours_on_path(
                cfg!(target_os = "macos"),
                crate::hooks::shipped_cli().as_deref(),
                keitora_on_path(&host.spawn, host.login_tools()),
            ),
            status_db: Some(homes.status_db()),
            claude_config_dir: Some(homes.user.claude_config.clone().into_os_string()),
            codex_home: Some(homes.user.codex_home.clone()),
            agents_dir: match &homes.agents {
                keitora_core::run::AgentDiscovery::Only(dir) => Some(dir.clone()),
                keitora_core::run::AgentDiscovery::Machine => None,
            },
            roots: Some(homes.path_roots()),
            tool_env: host.tools.clone(),
        }
    }
}

/// Whether a run on `homes` reads the machine itself (an installed run on the user's own
/// home), not only what the run was given.
fn machine_discovery(homes: &keitora_core::run::Homes) -> bool {
    homes.agents == keitora_core::run::AgentDiscovery::Machine
}

/// Whether `on_path`, the `keitora` a PATH finds, is the shipped CLI `shipped` once links
/// are followed; true when no `keitora` is found. A path that can't be resolved is another
/// CLI.
pub(crate) fn cli_is_shipped(on_path: Option<&Path>, shipped: &Path) -> bool {
    let Some(found) = on_path else {
        return true;
    };
    match (std::fs::canonicalize(found), std::fs::canonicalize(shipped)) {
        (Ok(a), Ok(b)) => a == b,
        _ => false,
    }
}

/// The `keitora` CLI on the children's `PATH` in `spawn`.
#[cfg(windows)]
pub(crate) fn keitora_on_path(
    spawn: &keitora_core::run::SpawnEnv,
    _login: Option<&keitora_core::run::ToolEnv>,
) -> Option<PathBuf> {
    keitora_core::run::tools::keitora_in_path(&spawn.path()?.to_string_lossy())
}

/// The `keitora` CLI on the login shell's `PATH` of `login`'s tools when given (a GUI app's
/// own `PATH` is not the user's there): a machine read, as the agents' machine discovery
/// is. Otherwise the one on the children's `PATH` in `spawn`, so a run on a given home
/// reads no machine.
#[cfg(not(windows))]
pub(crate) fn keitora_on_path(
    spawn: &keitora_core::run::SpawnEnv,
    login: Option<&keitora_core::run::ToolEnv>,
) -> Option<PathBuf> {
    match login {
        Some(tools) => tools.keitora_on_path().map(PathBuf::from),
        None => keitora_core::run::tools::keitora_in_path(&spawn.path()?.to_string_lossy()),
    }
}

/// A project's registry and its own config, from one read ([`State::config_by_key`]).
pub(crate) type ProjectRead = (UserConfig, ProjectConfig);

/// [`State::agent_target`] from a read already made (`None`: the config doesn't read).
pub(crate) fn agent_target_of(
    read: Option<&ProjectRead>,
    wt: &str,
) -> (keitora_tasks::CliKind, Option<String>) {
    let Some((user, config)) = read else {
        return (keitora_tasks::CliKind::Claude, None);
    };
    let cli = keitora_core::transfer::source_cli(user, config, wt);
    let resume = config.worktree_entry(wt).and_then(|entry| match cli {
        keitora_tasks::CliKind::Codex => entry.codex_thread_id,
        keitora_tasks::CliKind::Claude => entry.claude_session_id,
        keitora_tasks::CliKind::Antigravity => entry.antigravity_conversation_id,
    });
    (cli, resume)
}

/// What a launch of a CLI takes from its project's registry entry.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct LaunchSettings {
    /// The path saved for the CLI (the project's over the user's; `None`: nothing saved, or
    /// the config doesn't read).
    pub(crate) configured: Option<String>,
    /// The CLI's autonomy (off when the config doesn't read).
    pub(crate) autonomy: bool,
}

/// What a launch of `cli` takes from `read`, its project's registry entry (`None`: the
/// config doesn't read).
pub(crate) fn launch_settings_of(
    read: Option<&ProjectRead>,
    cli: keitora_tasks::CliKind,
) -> LaunchSettings {
    let Some((user, config)) = read else {
        return LaunchSettings::default();
    };
    LaunchSettings {
        configured: keitora_tasks::resolve_provider_path(cli, Some(config), user),
        autonomy: keitora_tasks::resolve_autonomy(cli, Some(config), user),
    }
}

/// Everything a job on the worker reads or writes.
pub(crate) struct State {
    /// The activity engine, over this backend's own read-only store handles.
    activity: ActivityEngine,
    pub(crate) stores: Arc<ReadStores>,
    /// The perf sampler's shared state, and the worktree roots it attributes by (kept
    /// current by the activity reads, so registry reads stay on the worker).
    perf: Arc<PerfShared>,
    perf_roots: Arc<Mutex<Vec<WorktreeRoot>>>,
    /// How many perf leases are held: the poll renews the sampler's lease while any is.
    pub(crate) perf_holders: Arc<AtomicUsize>,
    home: Home,
    opener: Arc<dyn Opener>,
    subscribers: Mutex<Vec<UnboundedSender<Event>>>,
    /// The home's sessions on its own server; `None` without a host.
    sessions: Option<Arc<Sessions>>,
    /// How the registry is read, shared with the settings services (and on live data, so is
    /// the project the app shows).
    pub(crate) view: RegistryView,
    /// What every flow may run and touch.
    pub(crate) guard: Arc<FlowGuard>,
    /// The backend's own transfer registry (never the process-wide one).
    pub(crate) transfers: TransferRegistry,
    /// The worktrees whose transfer body runs.
    pub(crate) holds: Arc<Holds>,
    /// The live lanes a Codex -> Claude transfer of this run moved, whose handoff summary
    /// may be typed into the Claude it relaunched, once.
    handoffs: Mutex<std::collections::HashSet<SessionKey>>,
    /// The worktree panes a transfer releases and a handoff is typed into: the home's
    /// sessions when it has a host, else none.
    pub(crate) panes: Arc<dyn PaneControl>,
    /// How a transfer runs Codex.
    pub(crate) launcher: Arc<dyn CodexLauncher>,
    /// How a served drive `read` reads a pane.
    pub(crate) reader: Arc<dyn PaneReader>,
    /// The lanes a dispatch just typed into, held until their agent's turn is seen.
    pub(crate) dispatch_holds: crate::tasks::SendHolds,
    /// Held from reading a lane's send gate to marking its hold, by a dispatch and by a
    /// drive send alike, so the two never type into one turn.
    pub(crate) send_gate: Mutex<()>,
    /// The drive requests' relaunch slots, wakes and runner.
    pub(crate) drive_rt: crate::flows::drive_serve::DriveRuntime,
    /// A drive request serve is in flight (one at a time).
    serving: AtomicBool,
    /// The projects whose drive requests wait for the next serve: a tick that finds a
    /// serve in flight leaves its projects here, and the next serve takes them.
    serve_pending: Mutex<std::collections::BTreeSet<String>>,
    /// When each project's drive requests were last served (unix ms), by resolved name:
    /// the health checks' last pass.
    passes: Mutex<std::collections::HashMap<String, i64>>,
    /// The backend still runs: cleared when it is dropped, so the threads it started
    /// do no more work.
    live: AtomicBool,
    /// The worker the drive request serves run on, and its thread (started on the first
    /// serve); the backend's drop waits for a serve on it, so none outlives the backend
    /// (nor the home under it).
    serve_worker: std::sync::OnceLock<(Worker, std::thread::ThreadId)>,
    /// This state, weakly, for the threads it starts.
    me: Weak<State>,
    /// Run in place of a drive request serve (tests).
    #[cfg(test)]
    serve_hook: Mutex<Option<ServeHook>>,
}

/// What a test runs in place of a drive request serve, with the serve's projects.
#[cfg(test)]
type ServeHook = Arc<dyn Fn(&[String]) + Send + Sync>;

/// Clears its flag when dropped.
struct ClearOnDrop<'a>(&'a AtomicBool);

impl Drop for ClearOnDrop<'_> {
    fn drop(&mut self) {
        self.0.store(false, Ordering::SeqCst);
    }
}

impl State {
    /// [`State::with_sessions`] with no sessions and the production flows.
    #[cfg(test)]
    pub(crate) fn new(home: Home, opener: Arc<dyn Opener>) -> Arc<State> {
        let kill = taskkill(&home.host.spawn);
        State::with_sessions(home, opener, None, FlowParts::production(kill))
    }

    /// The state of a backend on `home`: an activity engine over the home's UBT log (a
    /// process scan only where the home allows one), its own read-only store handles, and
    /// the home's sessions when it has a host.
    pub(crate) fn with_sessions(
        home: Home,
        opener: Arc<dyn Opener>,
        sessions: Option<Arc<Sessions>>,
        parts: FlowParts,
    ) -> Arc<State> {
        let stores = Arc::new(ReadStores::default());
        let probe: Arc<dyn UbtProbe> = if home.scan_processes {
            Arc::new(SysinfoProbe::default())
        } else {
            Arc::new(UnavailableProbe::default())
        };
        let ubt = UbtEngine::new(home.ubt_log.clone(), probe);
        let view = home.view();
        let app_env = parts
            .app_env
            .unwrap_or_else(|| live_app_env(&home.host.spawn));
        let login_path = sessions.as_ref().and_then(|se| se.host().login_path());
        // The live flows exist only with sessions, so only where the home has a server host
        // (none on an OS that runs no server); they judge by that host's rules.
        let live = sessions
            .as_ref()
            .and_then(|se| home.live_flows(app_env, se.host().rules()))
            .map(|l| l.with_login_path(login_path, home.host.login_shell_path));
        let guard = Arc::new(FlowGuard::new(system_env(&home.host.spawn)).with_live(live));
        let state = Arc::new_cyclic(|me| {
            let panes: Arc<dyn PaneControl> = match (parts.panes, &sessions) {
                (Some(p), _) => p,
                (None, Some(se)) => Arc::new(SessionPanes {
                    sessions: Arc::clone(se),
                    state: me.clone(),
                }),
                (None, None) => Arc::new(NoPanes),
            };
            let reader: Arc<dyn PaneReader> = match (parts.reader, &sessions) {
                (Some(r), _) => r,
                (None, Some(se)) => Arc::new(SessionReader {
                    sessions: Arc::clone(se),
                }),
                (None, None) => Arc::new(NoPaneReader),
            };
            State {
                activity: ActivityEngine::new(ubt, Arc::clone(&stores)),
                stores,
                perf: Arc::default(),
                perf_roots: Arc::default(),
                perf_holders: Arc::default(),
                home,
                opener,
                subscribers: Mutex::new(Vec::new()),
                sessions,
                view,
                guard,
                transfers: TransferRegistry::new(),
                holds: Arc::default(),
                handoffs: Mutex::default(),
                panes,
                launcher: parts.launcher,
                reader,
                dispatch_holds: Default::default(),
                send_gate: Mutex::new(()),
                drive_rt: Default::default(),
                serving: AtomicBool::new(false),
                serve_pending: Mutex::default(),
                passes: Mutex::default(),
                live: AtomicBool::new(true),
                serve_worker: std::sync::OnceLock::new(),
                me: me.clone(),
                #[cfg(test)]
                serve_hook: Mutex::default(),
            }
        });
        // The hook holds the state weakly: the engine lives inside the state, so a strong
        // reference would be a cycle.
        state.activity.set_on_change({
            let weak = Arc::downgrade(&state);
            move || {
                if let Some(s) = weak.upgrade() {
                    if s.is_live() {
                        s.send(Event::ActivityChanged);
                    }
                }
            }
        });
        state
    }

    /// Wait until every workflow discovery queued so far is installed and its change hook
    /// has returned.
    #[cfg(test)]
    pub(crate) fn drain_activity_discovery(&self) {
        self.activity.drain_discovery();
    }

    /// The home this backend runs on.
    pub(crate) fn home(&self) -> &Home {
        &self.home
    }

    /// This state, weakly, for a thread to hold.
    pub(crate) fn weak(&self) -> Weak<State> {
        self.me.clone()
    }

    /// Let the handoff summary of `key`'s live Codex -> Claude move be typed, once.
    pub(crate) fn admit_handoff(&self, key: &SessionKey) {
        lock(&self.handoffs).insert(key.clone());
    }

    /// Whether `key` has a live handoff summary this run may type.
    pub(crate) fn handoff_admitted(&self, key: &SessionKey) -> bool {
        lock(&self.handoffs).contains(key)
    }

    /// `key`'s handoff summary is typed (or gone): nothing more is admitted for it.
    pub(crate) fn settle_handoff(&self, key: &SessionKey) {
        lock(&self.handoffs).remove(key);
    }

    /// The registry config of the project registered as `key`, as this home resolves a
    /// project ([`State::configs_by_key`]).
    pub(crate) fn config_by_key(&self, key: &str) -> Option<ProjectRead> {
        let user = self.load().ok()?;
        let config = self.project_config(user.projects.get(key)?)?;
        Some((user, config))
    }

    /// `pref`'s config as this home resolves it ([`RegistryView::resolve`]).
    fn project_config(&self, pref: &keitora_tasks::ProjectRef) -> Option<ProjectConfig> {
        self.view.resolve(pref).ok()
    }

    /// The CLI `wt` of the project registered as `key` runs, as the registry says.
    pub(crate) fn cli_of(&self, key: &str, wt: &str) -> Option<keitora_tasks::CliKind> {
        let (user, config) = self.config_by_key(key)?;
        Some(keitora_core::transfer::source_cli(&user, &config, wt))
    }

    /// The install of `cli` an agent update on this home's live lanes targets: the one the
    /// live launcher vets for each lane running `cli`, each with its own project's saved path
    /// (every lane's when none runs it yet). `None` off live lanes that launch agents. A
    /// refusal when no lane's install passes the launcher, or when the lanes run different
    /// installs (an update would leave the others behind).
    pub(crate) fn live_update_exe(
        &self,
        cli: keitora_tasks::CliKind,
    ) -> Option<Result<PathBuf, BackendError>> {
        let se = self.sessions()?;
        if !se.launcher().can_launch() {
            return None;
        }
        let lanes = &se.paths().lanes;
        let user = self.load().ok();
        let mut configs: std::collections::HashMap<&str, Option<ProjectRead>> =
            std::collections::HashMap::new();
        let rows: Vec<(&crate::sessions::LiveLane, Option<ProjectRead>)> = lanes
            .iter()
            .map(|lane| {
                let read = configs
                    .entry(lane.key.as_str())
                    .or_insert_with(|| {
                        let user = user.as_ref()?;
                        let config = self.project_config(user.projects.get(&lane.key)?)?;
                        Some((user.clone(), config))
                    })
                    .clone();
                (lane, read)
            })
            .collect();
        let runs = |(lane, read): &&(&crate::sessions::LiveLane, Option<ProjectRead>)| {
            read.as_ref().is_some_and(|(user, config)| {
                keitora_core::transfer::source_cli(user, config, &lane.worktree) == cli
            })
        };
        let running: Vec<_> = rows.iter().filter(runs).collect();
        let asked = if running.is_empty() {
            rows.iter().collect()
        } else {
            running
        };
        let mut found: Vec<PathBuf> = Vec::new();
        let mut refusal = None;
        for (lane, read) in asked {
            let configured = launch_settings_of(read.as_ref(), cli).configured;
            match se.launcher().exe_for(cli, lane, configured.as_deref()) {
                Ok(exe)
                    if found
                        .iter()
                        .any(|f| keitora_tasks::path_key::same_path(f, &exe)) => {}
                Ok(exe) => found.push(exe),
                Err(e) => {
                    refusal.get_or_insert(e);
                }
            }
        }
        match found.as_slice() {
            [] => refusal.map(Err),
            [one] => Some(Ok(one.clone())),
            many => Some(Err(BackendError::Unavailable(format!(
                "your projects run different {} installs ({}): update each from a terminal",
                cli.spec().binary,
                many.iter()
                    .map(|p| p.display().to_string())
                    .collect::<Vec<_>>()
                    .join(", ")
            )))),
        }
    }

    /// Where `cli`'s agent update (`flow`, the call's own noun: its run or the stop before it)
    /// runs: a live home with the live flows, only with a user home an
    /// update pane opens in, and an install the lanes running `cli` share ([`State::live_update_exe`]). Read on the worker,
    /// when the call runs: the user's app may start or quit at any time.
    pub(crate) fn require_update_home(
        &self,
        cli: keitora_tasks::CliKind,
        flow: &str,
    ) -> Result<&LiveFlows, BackendError> {
        let live = self.guard.require_flows(flow)?;
        live.update_home().map_err(BackendError::Unavailable)?;
        if let Some(Err(e)) = self.live_update_exe(cli) {
            return Err(e);
        }
        Ok(live)
    }

    /// What a launch of `wt` of the project registered as `key` runs, from one registry
    /// read: the CLI the registry says it runs (Claude when the project's config doesn't
    /// read), and the conversation id it persisted for that CLI (Codex's thread, Claude's
    /// session, Antigravity's conversation).
    pub(crate) fn agent_target(
        &self,
        key: &str,
        wt: &str,
    ) -> (keitora_tasks::CliKind, Option<String>) {
        agent_target_of(self.config_by_key(key).as_ref(), wt)
    }

    /// Where the home finds each provider's CLI when nothing is configured.
    pub(crate) fn discover(&self) -> Discover {
        self.home.tools.discover()
    }

    /// Forget the home's discovery misses, so a CLI installed since shows at once.
    pub(crate) fn forget_discovery_misses(&self) {
        self.home.tools.forget_misses();
    }

    /// The registry key and configured worktrees of the one registered project resolved
    /// as `resolved`.
    ///
    /// Each registered project is first named cheaply ([`keitora_tasks::quick_project_name`]: its `keitora.toml`'s
    /// `[project].name`, or the scaffold's name for a file-less one, with no worktree or path
    /// resolution), and only the projects that may carry `resolved` are resolved in full, as
    /// this home resolves projects.
    pub(crate) fn project_by_name(&self, resolved: &str) -> Option<(String, Vec<String>)> {
        let (key, config) = self.project_config_by_name(resolved).ok()?;
        Some((key, config.worktrees()))
    }

    /// The directory of worktree `wt` in the one registered project resolved as `resolved`
    /// (as [`State::project_by_name`] resolves it); `None` when no project, or more than
    /// one, carries that name. It reads the registry only.
    pub(crate) fn worktree_dir(&self, resolved: &str, wt: &str) -> Option<PathBuf> {
        let (_, config) = self.project_config_by_name(resolved).ok()?;
        Some(config.worktree_path(wt))
    }

    /// The registry key and config of the one registered project resolved as `resolved`:
    /// `NotFound` when none is, `Invalid` when two are. A cheap name read first skips the
    /// projects that can't carry `resolved`.
    pub(crate) fn project_config_by_name(
        &self,
        resolved: &str,
    ) -> Result<(String, ProjectConfig), BackendError> {
        self.project_config_by_name_in(&self.load()?, resolved)
    }

    /// [`State::project_config_by_name`] over the registry `user` already read.
    pub(crate) fn project_config_by_name_in(
        &self,
        user: &UserConfig,
        resolved: &str,
    ) -> Result<(String, ProjectConfig), BackendError> {
        let candidates = user
            .projects
            .iter()
            .filter(|(_, pref)| {
                keitora_tasks::quick_project_name(pref).is_none_or(|n| n == resolved)
            })
            .filter_map(|(key, pref)| Some((key.clone(), self.project_config(pref)?)));
        resolve_unique(resolved, candidates, |(_, c)| c.project.name.as_str())
    }

    /// Whether the user terminated `wt` of the project registered as `key` (never, with no
    /// sessions).
    pub(crate) fn is_terminated(&self, key: &str, wt: &str) -> bool {
        self.sessions
            .as_ref()
            .is_some_and(|se| se.is_terminated(key, wt))
    }

    /// The generation of `wt`'s running session in the project registered as `key`; `None`
    /// when none runs (or with no sessions).
    pub(crate) fn session_gen(&self, key: &str, wt: &str) -> Option<u64> {
        self.sessions.as_ref()?.map().get(key, wt).map(|b| b.gen)
    }

    /// Whether the app's own pane for `wt` of the project registered as `key` runs the
    /// worktree's registry CLI in its foreground, other than its shell (real projects: an
    /// agent the user started there). `false` with no sessions, no pane or no answer.
    pub(crate) fn pane_runs_agent(&self, key: &str, wt: &str) -> bool {
        let (Some(se), Some(cli)) = (&self.sessions, self.cli_of(key, wt)) else {
            return false;
        };
        let Some(b) = se.map().get(key, wt) else {
            return false;
        };
        let io = se.io();
        io.processes(&b.pane()).is_ok_and(|procs| {
            crate::sessions::pane_io::runs_agent_cli(se.flavor(), &*io, &procs, cli, b.via_shim)
        })
    }

    /// What the app's own pane for `wt` of the project registered as `key` runs in its
    /// foreground besides its shell, from one read of its processes: nothing, the
    /// worktree's agent CLI, another program, or (no answer, no shell pid, a program with no
    /// image) unknown. A lane launched through a shim runs its agent under a script host,
    /// which counts as the agent (on Unix any program does: a script's host and a versioned
    /// file can have any name).
    pub(crate) fn pane_foreground(&self, key: &str, wt: &str) -> Foreground {
        const SCRIPT_HOSTS: [&str; 4] = ["node", "bun", "deno", "python"];
        let (Some(se), Some(cli)) = (&self.sessions, self.cli_of(key, wt)) else {
            return Foreground::Unknown;
        };
        let Some(b) = se.map().get(key, wt) else {
            return Foreground::Unknown;
        };
        let io = se.io();
        let Ok(procs) = io.processes(&b.pane()) else {
            return Foreground::Unknown;
        };
        let Some(shell) = procs.shell_pid else {
            return Foreground::Unknown;
        };
        let unix = se.flavor() == crate::server::agent::Flavor::Unix;
        let images: Vec<Option<String>> =
            crate::sessions::pane_io::candidate_pids(se.flavor(), &*io, &procs)
                .into_iter()
                .map(|pid| io.image_of(pid).map(|i| i.image))
                .collect();
        if images.is_empty() {
            // On Unix the shell's own pid may be the agent: an image that can't be read
            // leaves that open.
            let unread = || io.image_of(shell).is_none_or(|i| i.image.is_empty());
            return match unix && unread() {
                true => Foreground::Unknown,
                false => Foreground::Bare,
            };
        }
        let binary = cli.spec().binary;
        let agent = |image: &str| {
            crate::sessions::pane_io::image_is_binary(image, binary)
                || (b.via_shim && unix)
                || (b.via_shim
                    && SCRIPT_HOSTS
                        .iter()
                        .any(|h| crate::sessions::pane_io::image_is_binary(image, h)))
        };
        if images.iter().flatten().any(|i| agent(i)) {
            return Foreground::Agent;
        }
        match images.into_iter().collect::<Option<Vec<_>>>() {
            Some(known) => Foreground::Other(known.into_iter().next().unwrap_or_default()),
            None => Foreground::Unknown,
        }
    }

    /// Refuses while the sessions are held ([`crate::sessions::hold`]).
    pub(crate) fn refuse_held(&self) -> Result<(), BackendError> {
        self.sessions.as_ref().map_or(Ok(()), |se| se.refuse_held())
    }

    /// The running sessions whose worktree runs `cli`, keyed by resolved name;
    /// none with no sessions.
    pub(crate) fn live_sessions(&self, cli: keitora_tasks::CliKind) -> Vec<SessionKey> {
        let (Some(se), Ok(user)) = (&self.sessions, self.load()) else {
            return Vec::new();
        };
        // Each project's config resolved once, not once per binding, as reads resolve it.
        let configs: std::collections::HashMap<String, ProjectConfig> =
            self.configs_by_key(&user).into_iter().collect();
        let mut cli_of = std::collections::HashMap::new();
        let keys: Vec<SessionKey> = se
            .map()
            .all()
            .into_iter()
            .map(|((key, wt), binding)| {
                let k = SessionKey {
                    project: binding.resolved.clone(),
                    worktree: wt.clone(),
                };
                let runs = configs
                    .get(&key)
                    .map(|c| keitora_core::transfer::source_cli(&user, c, &wt));
                cli_of.insert(k.clone(), runs);
                k
            })
            .collect();
        keitora_core::agent_updates::model::sessions_of(keys, cli, |k| {
            cli_of.get(k).copied().flatten()
        })
    }

    /// Serve the pending drive requests of the projects resolved as `names`, and of any
    /// project an earlier call left waiting, on the serve worker, one serve at a time. A
    /// call that finds a serve in flight leaves its projects waiting for the next call (a
    /// tick that moved nothing still serves them). On real projects while no other Keitora
    /// app holds the user's `status.db`.
    pub(crate) fn serve_requests(&self, names: Vec<String>) {
        self.serve_requests_if(names, self.home().live_requests_open());
    }

    /// [`State::serve_requests`] with whether no other Keitora app holds the `status.db`
    /// already read (`open`).
    pub(crate) fn serve_requests_if(&self, names: Vec<String>, open: bool) {
        if !self.is_live() || !open {
            return;
        }
        let mut pending = lock(&self.serve_pending);
        pending.extend(names);
        if pending.is_empty() || self.serving.swap(true, Ordering::SeqCst) {
            return;
        }
        let names: Vec<String> = std::mem::take(&mut *pending).into_iter().collect();
        drop(pending);
        let me = self.me.clone();
        let batch = names.clone();
        let queued = self.serve_worker().0.queue(Box::new(move || {
            let Some(state) = me.upgrade() else {
                return;
            };
            // Cleared however the serve ends, a panic included.
            let _serving = ClearOnDrop(&state.serving);
            // Queued before the backend stopped, run after: nothing to serve, so the
            // backend's drop, which waits for this worker, isn't held up by it.
            if !state.is_live() {
                return;
            }
            // A panic ends this serve, never the worker: the next call serves again.
            let served = catch_unwind(AssertUnwindSafe(|| state.serve_batch(&batch)));
            if served.is_err() {
                eprintln!("keitora-app: serving the drive requests hit a bug");
                return;
            }
            let now = keitora_tasks::now_ms();
            let mut passes = lock(&state.passes);
            for name in &batch {
                passes.insert(name.clone(), now);
            }
        }));
        if !queued {
            eprintln!("keitora-app: couldn't serve the drive requests: the serve worker stopped");
            lock(&self.serve_pending).extend(names);
            self.serving.store(false, Ordering::SeqCst);
        }
    }

    /// Serve the drive requests of `batch`, on the serve worker. The serve never waits on
    /// another worker (a relaunch is handed to the session worker, a swap's waiter runs on
    /// its own thread), so [`State::stop`] waiting for it can't deadlock.
    fn serve_batch(&self, batch: &[String]) {
        #[cfg(test)]
        if let Some(hook) = lock(&self.serve_hook).clone() {
            return hook(batch);
        }
        flow_drive::serve(self, batch);
    }

    /// The worker the drive request serves run on, and its thread, started on first use.
    fn serve_worker(&self) -> &(Worker, std::thread::ThreadId) {
        self.serve_worker.get_or_init(|| {
            let (worker, thread) = Worker::spawn("keitora-real-drive-serve");
            let id = thread.thread().id();
            (worker, id)
        })
    }
    /// When `project`'s drive requests were last served (unix ms); `None` before the first
    /// serve.
    pub(crate) fn last_pass(&self, project: &str) -> Option<i64> {
        lock(&self.passes).get(project).copied()
    }

    /// Stop the threads this backend started from doing more work, and wait for a drive
    /// request serve in flight to end (one still queued then serves nothing).
    fn stop(&self) {
        self.live.store(false, Ordering::SeqCst);
        self.wait_for_serves();
    }

    /// Wait for the serves queued on the serve worker so far (none on the worker's own
    /// thread, where waiting would deadlock).
    pub(crate) fn wait_for_serves(&self) {
        let Some((worker, thread)) = self.serve_worker.get() else {
            return;
        };
        if *thread == std::thread::current().id() {
            return;
        }
        let (done, ended) = mpsc::channel::<()>();
        if worker.queue(Box::new(move || drop(done))) {
            // Disconnects once the marker ran (or was dropped unrun).
            let _ = ended.recv();
        }
    }

    /// Whether the backend still runs.
    pub(crate) fn is_live(&self) -> bool {
        self.live.load(Ordering::SeqCst)
    }

    /// Whether a drive request serve is in flight.
    #[cfg(test)]
    pub(crate) fn serving(&self) -> bool {
        self.serving.load(Ordering::SeqCst)
    }

    /// What the session rows are read through: the host's sessions laid over the hook
    /// rows, or the hook rows alone without a host.
    fn session_source(&self, user: &UserConfig) -> Box<dyn SessionSource> {
        match &self.sessions {
            Some(se) => Box::new(se.overlay(&self.view, user)),
            None => Box::new(HookRows),
        }
    }

    /// `config`'s session rows, as the rail shows them. With a host the overlay applies
    /// even before any hook created the task DB.
    pub(crate) fn session_rows(
        &self,
        user: &UserConfig,
        config: &ProjectConfig,
    ) -> Result<Vec<WorktreeSession>, BackendError> {
        let Some(se) = &self.sessions else {
            return hook_sessions(config);
        };
        let overlay = se.overlay(&self.view, user);
        let name = &config.project.name;
        match open_task_db(&config.tasks.db_path).map_err(failed)? {
            Some(local) => overlay.sessions(&local, name, config).map_err(failed),
            None => Ok(overlay.sessions_without_db(name, config)),
        }
    }

    /// Resolve a diff call's worktree through this home's registry.
    fn diff_target(&self, key: &str, worktree: &str) -> Result<diff::Target, BackendError> {
        diff::target(&self.load()?, &self.view, key, worktree)
    }

    /// The registry, read afresh.
    pub(crate) fn load(&self) -> Result<UserConfig, BackendError> {
        self.view.load().map_err(failed)
    }

    /// The registry, for a write: every registry and `keitora.toml` write goes through here.
    /// The `keitora` CLI writes the same file, so a write is refused when this build would
    /// drop a key it doesn't know (the file must round-trip first).
    pub(crate) fn registry_for_write(&self) -> Result<&Path, BackendError> {
        self.view.for_write().map_err(BackendError::Unavailable)
    }

    /// The sessions, when this backend has a host.
    pub(crate) fn sessions(&self) -> Option<&Arc<Sessions>> {
        self.sessions.as_ref()
    }

    /// Every project of `user` as a read resolves it, read-only, with its registry key. A
    /// project whose config doesn't resolve is left out.
    pub(crate) fn configs_by_key(&self, user: &UserConfig) -> Vec<(String, ProjectConfig)> {
        user.projects
            .iter()
            .filter_map(|(key, pref)| {
                let pc = self.project_config(pref)?;
                Some((key.clone(), pc))
            })
            .collect()
    }

    /// Every registered project's available worktrees, cached for the engine's TTL. A
    /// re-enumeration also refreshes the perf roots and prunes the store handles to the
    /// current projects' DBs; a registry that can't be read is an error, never "no
    /// worktrees", and leaves the last good list in place.
    fn worktrees_now(&self) -> Result<Vec<WtRef>, BackendError> {
        self.activity.try_worktrees(|| {
            let worktrees = enumerate_worktrees_in(&self.load()?, self.view.roots());
            let dbs: std::collections::HashSet<&std::path::Path> =
                worktrees.iter().map(|w| w.db_path.as_path()).collect();
            self.stores.retain(|p| dbs.contains(p));
            *lock(&self.perf_roots) = worktrees.iter().map(WtRef::root).collect();
            Ok(worktrees)
        })
    }

    /// Every registered project's worktree activity now. Nothing is busy: no server
    /// confirms a session here.
    fn activity_now(&self) -> Result<Vec<CoreActivity>, BackendError> {
        Ok(self
            .activity
            .compute(self.worktrees_now()?, &std::collections::HashSet::new()))
    }

    pub(crate) fn send(&self, event: Event) {
        broadcast(&mut lock(&self.subscribers), &event, Global);
    }

    /// The project registered as `key`, or `NotFound`.
    fn require<'a>(
        user: &'a UserConfig,
        key: &str,
    ) -> Result<&'a keitora_tasks::ProjectRef, BackendError> {
        user.projects
            .get(key)
            .ok_or_else(|| BackendError::NotFound(format!("project {key}")))
    }
}

/// The rail's `ProjectChanged` for `user`'s active project.
pub(crate) fn project_event(user: &UserConfig, roots: &PathRoots) -> Event {
    Event::ProjectChanged(registry::active_summary(user, roots).and_then(|s| map_one(&s)))
}

/// The core's events, as the rail's. Runs on the worker, so its re-reads are inline.
impl EmitSink for State {
    fn emit(&self, event: &str, _payload: serde_json::Value) {
        let event = match event {
            registry::PROJECT_CHANGED => match self.load() {
                Ok(user) => project_event(&user, self.view.roots()),
                Err(e) => {
                    // Never announce "no project" because a read failed.
                    eprintln!("keitora-app: not announcing the project change: {e}");
                    return;
                }
            },
            registry::PROJECTS_REORDERED => match self.load() {
                Ok(user) => Event::ProjectsReordered(user.ordered_project_names()),
                Err(e) => {
                    eprintln!("keitora-app: not announcing the new order: {e}");
                    return;
                }
            },
            registry::WORKTREES_CHANGED => Event::WorktreesChanged,
            registry::SESSIONS_CHANGED => Event::SessionsChanged,
            registry::TASKS_CHANGED => Event::TasksChanged,
            _ => return,
        };
        self.send(event);
    }
}

/// Send `event` to every subscriber, dropping the ones that are gone, and count the event,
/// its deliveries and the subscriber count into `probe`.
fn broadcast(subs: &mut Vec<UnboundedSender<Event>>, event: &Event, probe: impl Probe) {
    probe.inc(Counter::EventsSent);
    subs.retain(|tx| tx.unbounded_send(event.clone()).is_ok());
    let delivered = subs.len() as u64;
    probe.inc_by(Counter::EventDeliveries, delivered);
    probe.set_max(Gauge::SubscribersPeak, delivered);
}

pub(crate) type Job = Box<dyn FnOnce() + Send>;

/// One thread that runs blocking work in submission order. It ends once the backend is
/// dropped and its queue is drained; it is never joined.
pub(crate) struct Worker {
    tx: mpsc::Sender<Job>,
}

impl Worker {
    /// A worker thread named `name`.
    pub(crate) fn spawn(name: &str) -> (Worker, std::thread::JoinHandle<()>) {
        let (tx, rx) = mpsc::channel::<Job>();
        let handle = std::thread::Builder::new()
            .name(name.into())
            .spawn(move || {
                for job in rx {
                    job();
                }
            })
            .expect("spawning the backend worker");
        (Worker { tx }, handle)
    }

    /// Queue `job` on the worker; `false` once it has stopped.
    fn queue(&self, job: Job) -> bool {
        self.tx.send(job).is_ok()
    }

    /// Where jobs are queued on the worker (it runs while one of these lives).
    pub(crate) fn sender(&self) -> mpsc::Sender<Job> {
        self.tx.clone()
    }

    /// Run `f` on the worker. A panicking job answers `Failed`; a stopped worker
    /// answers `Unavailable`. The time the job waited in the queue is recorded as the
    /// worker queue wait (jobs queued through [`Self::sender`] directly are not measured).
    pub(crate) fn run<T: Send + 'static>(
        &self,
        f: impl FnOnce() -> Result<T, BackendError> + Send + 'static,
    ) -> BackendFuture<T> {
        self.run_probed(f, Global)
    }

    /// [`Self::run`], recording the queue wait into `probe` (no clock is read when the probe
    /// records nothing).
    fn run_probed<T: Send + 'static, P: Probe + Send + 'static>(
        &self,
        f: impl FnOnce() -> Result<T, BackendError> + Send + 'static,
        probe: P,
    ) -> BackendFuture<T> {
        let queued = P::ACTIVE.then(std::time::Instant::now);
        let (tx, rx) = oneshot::channel();
        let job: Job = Box::new(move || {
            if let Some(queued) = queued {
                let waited = u64::try_from(queued.elapsed().as_micros()).unwrap_or(u64::MAX);
                probe.record_us(Hist::WorkerQueueWait, waited);
            }
            let r = catch_unwind(AssertUnwindSafe(f))
                .unwrap_or_else(|_| Err(failed("the backend worker hit a bug".into())));
            let _ = tx.send(r);
        });
        if !self.queue(job) {
            return future::ready(Err(stopped())).boxed();
        }
        rx.map(|r| r.unwrap_or_else(|_| Err(stopped()))).boxed()
    }
}

/// The poll's after-tick hook: queue [`Sessions::check_quit`] through `queue` (the session
/// worker's) unless one is already queued and not yet started, so a slow worker never
/// gathers a backlog. Holds the sessions and the state weakly.
pub(crate) fn quit_hook(
    sessions: Weak<Sessions>,
    state: Weak<State>,
    queue: impl Fn(Job) -> bool + Send + Sync + 'static,
) -> crate::poll::AfterTick {
    let queued = Arc::new(AtomicBool::new(false));
    Arc::new(move || {
        if queued.swap(true, Ordering::SeqCst) {
            return;
        }
        let (se, st, flag) = (sessions.clone(), state.clone(), Arc::clone(&queued));
        let job: Job = Box::new(move || {
            flag.store(false, Ordering::SeqCst);
            let (Some(se), Some(st)) = (se.upgrade(), st.upgrade()) else {
                return;
            };
            if catch_unwind(AssertUnwindSafe(|| se.check_quit(&st))).is_err() {
                eprintln!("keitora-app: checking for quit agents hit a bug");
            }
        });
        if !queue(job) {
            queued.store(false, Ordering::SeqCst);
        }
    })
}

/// The answer of a call made after the backend stopped.
pub(crate) fn stopped() -> BackendError {
    BackendError::Unavailable("the backend has stopped".into())
}

pub(crate) fn failed(m: String) -> BackendError {
    BackendError::Failed(m)
}

/// What a session action on real projects with no lane yet answers: the lanes are fixed at
/// start-up, so a project added since opens its terminal at the next start.
pub const LANES_PENDING: &str =
    "this project's terminal opens the next time Keitora starts: quit and reopen it";

/// No session worker: on real projects with no lane yet ([`LANES_PENDING`]), else no
/// private herdr server.
fn no_sessions<T: Send + 'static>(state: &State) -> BackendFuture<T> {
    if state.home.lanes_pending() {
        return future::ready(Err(BackendError::Unavailable(LANES_PENDING.into()))).boxed();
    }
    no_private_server()
}

/// The refusal of every action on a herdr server: this backend holds none of its own, and
/// never acts on another (the live one above all).
fn no_private_server<T: Send + 'static>() -> BackendFuture<T> {
    future::ready(Err(BackendError::Unavailable(
        "no private herdr server: this backend runs none, and acts on no other".into(),
    )))
    .boxed()
}

/// How long `wait_for_sessions` waits for recovery to settle, and how often it looks.
const SETTLE_CAP: std::time::Duration = std::time::Duration::from_secs(30);
const SETTLE_POLL: std::time::Duration = std::time::Duration::from_millis(5);
/// How long a daemon restart waits for recovery to take it up, and how often it looks.
const PUBLISH_WAIT: std::time::Duration = std::time::Duration::from_secs(2);
const PUBLISH_POLL: std::time::Duration = std::time::Duration::from_millis(2);

/// Run blocking `f` on a thread of its own and answer with its result (a wait that must
/// not hold a worker, nor the caller's executor).
fn on_thread<T: Send + 'static>(
    f: impl FnOnce() -> Result<T, BackendError> + Send + 'static,
) -> BackendFuture<T> {
    let (tx, rx) = oneshot::channel();
    let spawned = std::thread::Builder::new()
        .name("keitora-real-wait".into())
        .spawn(move || {
            let r = catch_unwind(AssertUnwindSafe(f))
                .unwrap_or_else(|_| Err(failed("a backend wait hit a bug".into())));
            let _ = tx.send(r);
        });
    if let Err(e) = spawned {
        return future::ready(Err(failed(format!("could not start a wait: {e}")))).boxed();
    }
    rx.map(|r| r.unwrap_or_else(|_| Err(stopped()))).boxed()
}

/// Whether recovery has settled what it started: it published at least once, reads
/// healthy, waiting for memory, or paused, and no resume thread still runs (a resume the
/// machine no longer waits for may still be finishing its steps). A recovery closed with
/// the backend has settled once its resume threads ended.
pub(crate) fn recovery_settled(se: &Sessions) -> bool {
    let Some(r) = se.recovery() else {
        return true;
    };
    let idle = r.handle.resume_threads().count() == 0;
    if r.closed() {
        return idle;
    }
    // Held sessions start nothing, nor do those whose server was stopped while held.
    if se.hold_quiet() {
        return true;
    }
    r.seq() >= 1
        && matches!(
            r.phase(),
            Phase::Healthy | Phase::AwaitHeadroom | Phase::Paused
        )
        && idle
}

/// Wire the sessions to a recovery driver of their own: its handle and published view go
/// to the sessions (and the transfer holds), and the driver runs over an executor that
/// starts and reconciles the server on `session_worker`. Its resumes run as `tuning`
/// dispatches them: on their own threads, up to the machine's cap at once, by default.
/// Its parameters come from `tuning` or, by default, the home's registry (read once; the
/// defaults when it can't be read).
fn start_recovery(
    se: &Arc<Sessions>,
    state: &Arc<State>,
    session_worker: &Worker,
    tuning: SessionTuning,
) {
    let params = tuning.recovery.unwrap_or_else(|| {
        state
            .load()
            .map(|user| RecoveryParams::from_config(&user.pty.herdr.recovery))
            .unwrap_or_default()
    });
    let (handle, view, parked) = keitora_core::recovery::driver::controller(
        params,
        Box::new(keitora_core::recovery::driver::NoopRecorder),
    );
    state.holds.tell_recovery(handle.clone());
    se.attach_recovery(Recovery::new(handle, view));
    let exec = GpuiExecutor::new(
        WorkerLink {
            sessions: Arc::downgrade(se),
            state: Arc::downgrade(state),
            worker: session_worker.sender(),
        },
        tuning.headroom,
    );
    if let Err(e) = parked.with_dispatch(tuning.dispatch).spawn(Box::new(exec)) {
        eprintln!("keitora-app: no recovery for the home's herdr server: {e}");
    }
}

/// Start the perf sampler over `s` unless it runs (it renews its lease either way), seeding
/// its worktree roots first. On the worker.
pub(crate) fn start_perf(s: &Arc<State>) {
    // The roots follow the registry; an unreadable one keeps the last good roots.
    let _ = s.worktrees_now();
    let roots = Arc::clone(&s.perf_roots);
    let worktrees: WorktreesFn = Arc::new(move || lock(&roots).clone());
    let sink = Arc::new(PerfSink(Arc::downgrade(s)));
    s.perf.subscribe(|| Arc::new(NoSource), sink, worktrees);
}

impl State {
    /// While a perf lease is held: keep the sampler's lease from lapsing, and whether the
    /// sampler stopped anyway (it must be started again).
    pub(crate) fn renew_perf(&self) -> bool {
        if self.perf_holders.load(Ordering::SeqCst) == 0 {
            return false;
        }
        self.perf.lease.renew(std::time::Instant::now());
        !self.perf.running.load(Ordering::SeqCst)
    }
}

/// The perf sampler's sink: a new snapshot is announced to the rail's subscribers, for as
/// long as the backend lives.
struct PerfSink(Weak<State>);

impl EmitSink for PerfSink {
    fn emit(&self, event: &str, _payload: serde_json::Value) {
        if event == SNAPSHOT_EVENT {
            if let Some(state) = self.0.upgrade() {
                state.send(Event::PerfSnapshot);
            }
        }
    }
}

fn empty<T: Default + Send + 'static>() -> BackendFuture<T> {
    future::ready(Ok(T::default())).boxed()
}

/// A core value as the model's, through the JSON both share; `None` (logged) when it
/// doesn't map.
pub(crate) fn map_one<T: DeserializeOwned>(v: &impl Serialize) -> Option<T> {
    serde_json::to_value(v)
        .and_then(serde_json::from_value)
        .map_err(|e| eprintln!("keitora-app: dropping a value the rail can't read: {e}"))
        .ok()
}

/// A session key as the update dialog's.
fn update_session(k: &SessionKey) -> serde_json::Value {
    serde_json::json!({ "project": k.project, "worktree": k.worktree })
}

/// Core rows as the model's, one by one, dropping (and logging) any that don't map.
pub(crate) fn map_rows<T: DeserializeOwned>(
    rows: impl IntoIterator<Item = impl Serialize>,
) -> Vec<T> {
    rows.into_iter().filter_map(|r| map_one(&r)).collect()
}

/// A core overview as the model's: its worktree and session rows mapped one by one.
fn map_overview(o: projects::ProjectOverview) -> Option<ProjectOverview> {
    let worktrees: Vec<WorktreeInfo> = map_rows(o.worktrees);
    let sessions: Vec<ModelSession> = map_rows(o.sessions);
    let mut v = serde_json::json!({
        "key": o.key, "resolved_name": o.resolved_name, "active_tasks": o.active_tasks,
    });
    v["worktrees"] = serde_json::to_value(worktrees).ok()?;
    v["sessions"] = serde_json::to_value(sessions).ok()?;
    map_one(&v)
}

/// The one item of `items` whose resolved name (`name_of`) is `resolved`: `NotFound` when
/// no registered project resolves to it, `Invalid` when two do.
pub(crate) fn resolve_unique<T>(
    resolved: &str,
    items: impl IntoIterator<Item = T>,
    name_of: impl Fn(&T) -> &str,
) -> Result<T, BackendError> {
    let mut found = items.into_iter().filter(|t| name_of(t) == resolved);
    let one = found
        .next()
        .ok_or_else(|| BackendError::NotFound(format!("project {resolved}")))?;
    if found.next().is_some() {
        return Err(BackendError::Invalid(format!(
            "two registered projects resolve to {resolved}"
        )));
    }
    Ok(one)
}

/// The registry's active project, resolved (registry only: no environment, no cwd).
pub(crate) fn active_config(view: &RegistryView, user: &UserConfig) -> Option<ProjectConfig> {
    let (_, pref) = user.active_project()?;
    view.resolve(pref).ok()
}

/// `config`'s sessions: its task DB's hook rows, read-only, as written and stale (no
/// live views). None before any hook wrote the DB.
fn hook_sessions(config: &ProjectConfig) -> Result<Vec<WorktreeSession>, BackendError> {
    let Some(local) = open_task_db(&config.tasks.db_path).map_err(failed)? else {
        return Ok(Vec::new());
    };
    reconciled_sessions_in(&local, None, &config.project.name, config)
        .map(|r| r.sessions)
        .map_err(failed)
}

/// The task DB at `db`, read-only; `None` before any hook created it. A path that can't
/// be checked is not missing: it fails like a DB that can't be opened.
pub(crate) fn open_task_db(db: &std::path::Path) -> Result<Option<LocalStore>, String> {
    if !db
        .try_exists()
        .map_err(|e| format!("{}: {e}", db.display()))?
    {
        return Ok(None);
    }
    LocalStore::open_read_only(&db.to_string_lossy())
        .map(Some)
        .map_err(|e| e.to_string())
}

pub(crate) mod exec;
mod surface;

pub use exec::Exec;
use surface::LiveDiff;

/// The system's tree killer, by full path (never looked up on `PATH`). There is none on
/// Unix, where a flow ends its child's process group instead.
pub(crate) fn taskkill(env: &keitora_core::run::SpawnEnv) -> PathBuf {
    if cfg!(unix) {
        return PathBuf::new();
    }
    let system = env
        .get("SystemRoot")
        .map(OsString::from)
        .unwrap_or_else(|| r"C:\Windows".into());
    PathBuf::from(system).join("System32").join("taskkill.exe")
}

/// The app's own value in `env` of each of `names` it has: the app's environment as a flow
/// reads it.
fn app_env_of<'a>(
    env: &keitora_core::run::SpawnEnv,
    names: impl IntoIterator<Item = &'a str>,
) -> Vec<(String, OsString)> {
    names
        .into_iter()
        .filter_map(|name| env.get(name).map(|v| (name.to_string(), v.to_os_string())))
        .collect()
}

/// The app's own value in `env` of each of the system variables a spawned CLI keeps.
pub(crate) fn system_env(env: &keitora_core::run::SpawnEnv) -> Vec<(String, OsString)> {
    app_env_of(env, LIVE_SYSTEM_VARS)
}

/// The app's own `PATH`, [`LIVE_CHILD_VARS`] and [`NPM_PREFIX_VARS`] in `env`: what a live
/// flow's Codex takes from the app's environment, and how its npm finds its prefix.
pub(crate) fn live_app_env(env: &keitora_core::run::SpawnEnv) -> Vec<(String, OsString)> {
    app_env_of(
        env,
        ["PATH"]
            .into_iter()
            .chain(NPM_PREFIX_VARS)
            .chain(LIVE_CHILD_VARS),
    )
}

/// Keitora's live backend: every Surface over one home, on one executor. The app takes
/// its [`Keitora`] handle ([`Live::keitora`]); the rest is for the app's session smoke and
/// for tests.
pub struct Live {
    /// Every Surface but Diff.
    pub(crate) exec: Arc<Exec>,
    pub(crate) diff: Arc<LiveDiff>,
}

/// Give `git` and `gh` (through `slot`) the `PATH` a run on `host` spawns with: at once
/// the inherited `PATH` behind the usual tool folders (Homebrew, `/usr/local/bin`,
/// `~/.local/bin`), then, on a run that asks the login shell, the login shell's `PATH` in
/// front, worked out off this thread (the shell may take seconds). Only the host that set
/// the slot's base upgrades it. Returns the thread that asks the shell, if one does.
#[cfg_attr(not(unix), allow(dead_code))] // the slot is applied on unix only
fn set_spawn_path(
    host: &HostEnv,
    slot: &'static keitora_tasks::SpawnPathSlot,
) -> Option<std::thread::JoinHandle<()>> {
    let inherited = host.spawn.path().map(|p| p.to_string_lossy());
    let base = keitora_tasks::prepend_path_dirs(
        &keitora_tasks::extra_path_dirs(host.user_home.as_deref()),
        inherited.as_deref(),
    );
    if !slot.set_base(base.into()) {
        return None;
    }
    let tools = host.login_tools().cloned()?;
    std::thread::Builder::new()
        .name("keitora-spawn-path".into())
        .spawn(move || {
            if tools.login_answer().is_ok() {
                if let Some(path) = tools.unix_spawn_path() {
                    slot.upgrade(path.into());
                }
            }
        })
        .ok()
}

impl Live {
    /// The live backend over `home`, its sessions on `host`'s server. The host is kept only
    /// on a home with shell lanes: on a registry-only home it is dropped unused, and every
    /// session action answers `Unavailable` with no host call. The server starts as the
    /// session worker's first job.
    pub fn open(home: Home, opener: Arc<dyn Opener>, host: Option<HostParts>) -> Live {
        Self::open_with(home, opener, host, false)
    }

    /// [`Live::open`] with the sessions held: the server starts and nothing is resumed until
    /// [`Exec::move_hold`]'s hold is dropped, which the caller must see to.
    pub fn open_held(home: Home, opener: Arc<dyn Opener>, host: Option<HostParts>) -> Live {
        Self::open_with(home, opener, host, true)
    }

    fn open_with(home: Home, opener: Arc<dyn Opener>, host: Option<HostParts>, hold: bool) -> Live {
        #[cfg(unix)]
        set_spawn_path(&home.host, keitora_tasks::unix_spawn_path_slot());
        let mut parts = SettingsParts::production(&home.host);
        // The shell lanes are quiet: no agent-update schedule probing or fetching.
        if home.real_projects() {
            parts.schedule = false;
        }
        let flows = FlowParts::production(taskkill(&home.host.spawn));
        let flavor = host.as_ref().map(|h| h.host.rules().flavor());
        let tuning = SessionTuning {
            live_launcher: live_launcher(&home, flavor),
            hold,
            ..SessionTuning::for_host(&home.host)
        };
        let hooks = Some(HookParts::production(&home.host));
        let health = Some(HealthParts::production(&home.host));
        Live::over(Exec::build(
            home, opener, parts, host, flows, hooks, health, tuning,
        ))
    }

    /// A backend whose settings services run through `parts` (tests inject fakes).
    #[cfg(test)]
    pub(crate) fn with_settings(home: Home, opener: Arc<dyn Opener>, parts: SettingsParts) -> Live {
        Self::with_parts(home, opener, parts, None, SessionTuning::default())
    }

    /// [`Live::open`] whose recovery runs with `tuning` (another crate's
    /// tests inject quick parameters and a headroom source they control), with no
    /// agent-update schedule. Like every test constructor it writes no session hooks.
    #[cfg(any(test, feature = "test-support"))]
    pub fn with_tuned_sessions(
        home: Home,
        opener: Arc<dyn Opener>,
        host: Option<HostParts>,
        tuning: SessionTuning,
    ) -> Live {
        let mut parts = SettingsParts::production(&home.host);
        parts.schedule = false;
        Self::with_parts(home, opener, parts, host, tuning)
    }

    /// A backend whose settings services run through `parts`, whose sessions run on
    /// `host` and whose recovery runs with `tuning` (tests inject fakes).
    #[cfg(any(test, feature = "test-support"))]
    pub(crate) fn with_parts(
        home: Home,
        opener: Arc<dyn Opener>,
        parts: SettingsParts,
        host: Option<HostParts>,
        tuning: SessionTuning,
    ) -> Live {
        let flows = FlowParts::production(taskkill(&home.host.spawn));
        Self::with_flow_parts(home, opener, parts, host, flows, tuning)
    }

    /// A backend whose flows run through `flows` (tests inject fakes). It writes no
    /// session hooks: a test that wants the writer runs it itself.
    #[cfg(any(test, feature = "test-support"))]
    pub(crate) fn with_flow_parts(
        home: Home,
        opener: Arc<dyn Opener>,
        parts: SettingsParts,
        host: Option<HostParts>,
        flows: FlowParts,
        tuning: SessionTuning,
    ) -> Live {
        Live::over(Exec::build(
            home, opener, parts, host, flows, None, None, tuning,
        ))
    }

    /// A backend with the health monitor on `health`'s timing and lookups, and no session
    /// hook writer (its repairs fill hook files themselves).
    #[cfg(test)]
    pub(crate) fn with_health(home: Home, opener: Arc<dyn Opener>, health: HealthParts) -> Live {
        let flows = FlowParts::production(taskkill(&home.host.spawn));
        let parts = tests::settings::parts(Arc::default());
        let tuning = SessionTuning::default();
        Live::over(Exec::build(
            home,
            opener,
            parts,
            None,
            flows,
            None,
            Some(health),
            tuning,
        ))
    }

    /// [`Live::with_health`] whose sessions run on `host` with `tuning`.
    #[cfg(test)]
    pub(crate) fn with_sessions_and_health(
        home: Home,
        opener: Arc<dyn Opener>,
        host: Option<HostParts>,
        tuning: SessionTuning,
        health: HealthParts,
    ) -> Live {
        let flows = FlowParts::production(taskkill(&home.host.spawn));
        let parts = tests::settings::parts(Arc::default());
        Live::over(Exec::build(
            home,
            opener,
            parts,
            host,
            flows,
            None,
            Some(health),
            tuning,
        ))
    }

    /// The Surfaces over `exec`.
    fn over(exec: Exec) -> Live {
        let exec = Arc::new(exec);
        Live {
            diff: Arc::new(LiveDiff::new(&exec)),
            exec,
        }
    }

    /// The handle over this backend's Surfaces, with the app's updater (`UpdatesOff` when
    /// there is none).
    pub fn keitora(&self, updates: Arc<dyn Updates>) -> Keitora {
        Keitora {
            sessions: self.exec.clone(),
            tasks: self.exec.clone(),
            projects: self.exec.clone(),
            diff: self.diff.clone(),
            settings: self.exec.clone(),
            agent_updates: self.exec.clone(),
            updates,
            perf: self.exec.clone(),
            events: self.exec.clone(),
        }
    }

    /// How many holders the diff watcher of `worktree` in project `key` has.
    #[cfg(test)]
    pub fn diff_watchers(&self, key: &str, worktree: &str) -> usize {
        self.diff.watchers(key, worktree)
    }
}

/// The executor under every Surface: the app's session smoke and tools call its `pub`
/// methods (the sessions' panes and waits, a poll on demand) through it, and the crate's own
/// tests and plumbing the rest.
impl std::ops::Deref for Live {
    type Target = Exec;
    fn deref(&self) -> &Exec {
        &self.exec
    }
}

#[cfg(test)]
pub(crate) mod tests;
