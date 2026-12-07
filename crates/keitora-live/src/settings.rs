//! The settings drawer's backend: the dependency setup and agent CLI update tracking from
//! `keitora_core`, wired to the [`Home`]'s own registry and tools, on a worker of their own
//! (a `--version` probe can take seconds, and the rail's worker never waits on one).
//!
//! What runs here:
//! - Probes read `PATH` and run `--version` on tools; update checks fetch the latest
//!   release over the app's own HTTP client.
//! - The dependency service runs on every home with a Keitora home: herdr is the registry's
//!   pin (any path) or the Run settings' herdr, an install downloads into the Keitora home
//!   over the app's own HTTP client ([`crate::deps_net`]), and its file reads never write
//!   ([`ReadOnlyFs`]).
//! - Settings writes (a skip, the check interval, the herdr pin) go to the home's own
//!   registry, through the registry funnel.
//! - An agent update runs on real projects (the user's own CLI, by an absolute vetted
//!   program), in the update pane the sessions provide, after the flow guard passed its
//!   program (see [`crate::flows::agent_update`]).

use std::io;
use std::path::{Path, PathBuf};
use std::sync::{mpsc, Arc, Mutex, OnceLock, Weak};
use std::time::{Duration, Instant};

use futures::future::{self, FutureExt};
use keitora_core::agent_updates::probe::{latest_with, Prober};
use keitora_core::agent_updates::version::{
    base_spawn_path, cached_version_with, invalidate_version, parse_codex_version_output,
    path_for_exe, probe_cli_version, VersionCache,
};
use keitora_core::agent_updates::{model as update_model, run_schedule, AgentUpdates};
use keitora_core::deps::floor::FloorSlot;
use keitora_core::deps::manifest::Platform;
use keitora_core::deps::{
    DepsContext, DepsHost, DepsParts, DepsService, Fs, HerdrConfig, InstallError, Installer, Proc,
    ProcError, ProcOutput, ProcSpec, RealFs, RealProc, Tier, UnpackError,
};
use keitora_core::locks::lock;
use keitora_core::providers::cli_availability_with;
use keitora_core::EmitSink;
use keitora_surfaces::agent_updates::{AgentUpdatesSnapshot, RunPlan, UpdateSession};
use keitora_surfaces::providers::ByCli;
use keitora_surfaces::{BackendError, BackendFuture, Event};
use keitora_surfaces::{CliKind, DepsStatus, DepsTier, DoctorRow};
use keitora_tasks::UserConfig;
use serde::de::DeserializeOwned;

use crate::flows::agent_update::{self, PaneCell};
use crate::flows::{decode, prompt_event, FlowGuard};
use crate::real::{active_config, map_one, State, Worker};
use crate::registry_view::RegistryView;

/// An HTTP GET of a URL's text, `None` on any failure.
pub(crate) type Fetch = Arc<dyn Fn(&str) -> Option<String> + Send + Sync>;
/// Where a provider's CLI is found when nothing is configured.
pub(crate) type Discover = Arc<dyn Fn(keitora_tasks::CliKind) -> Option<String> + Send + Sync>;
/// On real projects whose lanes launch agents: the install of a CLI an update there targets
/// ([`State::live_update_exe`]), or its refusal; `None` when there is no launcher to ask or
/// the CLI isn't one a lane launches.
type LiveExe =
    Arc<dyn Fn(keitora_tasks::CliKind) -> Option<Result<PathBuf, BackendError>> + Send + Sync>;

/// Where a home finds the agent CLIs.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) enum Discovery {
    /// Nowhere (tests: nothing is discovered or run).
    #[default]
    Nothing,
    /// The machine's discovery (`PATH`, the CLIs' usual install folders).
    Machine,
    /// Only in this folder, never a fallback to the machine.
    Only(PathBuf),
}

/// Where the settings calls find the agent CLIs, herdr and the user's homes, as the Run
/// settings name them.
#[derive(Clone, Debug, Default)]
pub(crate) struct Tools {
    /// The user's home.
    pub(crate) user_home: Option<PathBuf>,
    /// Codex's home; `None`: under the user's home.
    pub(crate) codex_home: Option<PathBuf>,
    /// The Keitora home a dependency install downloads into; `None`: no dependency service.
    pub(crate) keitora_home: Option<PathBuf>,
    /// The herdr the Run settings name, used when the registry pins none.
    pub(crate) herdr_bin: Option<PathBuf>,
    /// Where the agent CLIs are found.
    pub(crate) discover: Discovery,
    /// The run's tool discovery ([`keitora_core::run::ToolEnv`]), which machine discovery
    /// goes through; `None`: no run's (a test's home), and machine discovery finds nothing.
    pub(crate) tool_env: Option<keitora_core::run::ToolEnv>,
}

impl Tools {
    /// Codex's home: the Run settings' (`CODEX_HOME` when set, else `~/.codex`, as Codex
    /// itself resolves it).
    pub(crate) fn codex_home(&self) -> Option<PathBuf> {
        self.codex_home_with(None)
    }

    /// [`Tools::codex_home`] with `env_codex_home` as the user's `CODEX_HOME` (an agent
    /// environment's own value wins over the settings').
    pub(crate) fn codex_home_with(
        &self,
        env_codex_home: Option<&std::ffi::OsStr>,
    ) -> Option<PathBuf> {
        env_codex_home
            .filter(|h| !h.is_empty())
            .map(PathBuf::from)
            .or_else(|| self.codex_home.clone())
            .or_else(|| self.user_home.as_ref().map(|h| h.join(".codex")))
    }

    pub(crate) fn user_home(&self) -> Option<PathBuf> {
        self.user_home.clone()
    }

    pub(crate) fn discover(&self) -> Discover {
        match &self.discover {
            Discovery::Only(bin) => {
                let bin = bin.clone();
                Arc::new(move |cli| in_bin(&bin, cli.spec().binary))
            }
            Discovery::Machine => match self.tool_env.clone() {
                Some(tools) => Arc::new(move |cli| tools.discover_cli_cached(cli)),
                None => Arc::new(|_| None),
            },
            Discovery::Nothing => Arc::new(|_| None),
        }
    }

    /// The run's tool discovery when the agent CLIs are found on the machine.
    fn machine_tools(&self) -> Option<&keitora_core::run::ToolEnv> {
        self.tool_env
            .as_ref()
            .filter(|_| matches!(self.discover, Discovery::Machine))
    }

    /// Forget the machine discovery's misses, so a CLI installed since shows at once.
    pub(crate) fn forget_misses(&self) {
        if let Some(tools) = self.machine_tools() {
            tools.forget_misses();
        }
    }
}

/// `name` in `bin` as an executable file (`.exe` or `.cmd` on Windows first).
fn in_bin(bin: &Path, name: &str) -> Option<String> {
    let names: Vec<String> = if cfg!(windows) {
        vec![
            format!("{name}.exe"),
            format!("{name}.cmd"),
            name.to_string(),
        ]
    } else {
        vec![name.to_string()]
    };
    names
        .into_iter()
        .map(|n| bin.join(n))
        .find(|p| p.is_file())
        .map(|p| p.to_string_lossy().into_owned())
}

/// The home's registry, read through the backend's own view of it (a clone).
#[derive(Clone)]
struct Registry(RegistryView);

impl Registry {
    /// The registry as the backend reads it.
    fn load(&self) -> Result<UserConfig, String> {
        self.0.load()
    }

    /// The registry for a write, once it round-trips ([`RegistryView::for_write`]).
    fn writable(&self) -> Result<&Path, String> {
        self.0.for_write()
    }
}

// ── Agent CLI versions ───────────────────────────────────────────────────────

/// `<exe> --version`, per CLI, and forgetting it after an update.
pub(crate) trait Versions: Send + Sync {
    fn installed(
        &self,
        guard: &FlowGuard,
        cli: keitora_tasks::CliKind,
        exe: &str,
    ) -> Option<String>;
    fn invalidate(&self, cli: keitora_tasks::CliKind, exe: &str);
}

/// The real probes, cached per executable (a miss for a while), one cache per CLI, on the
/// run's tools' `PATH`.
#[derive(Default)]
pub(crate) struct MachineVersions {
    caches: [VersionCache; keitora_tasks::CLI_COUNT],
    tools: Option<keitora_core::run::ToolEnv>,
}

impl MachineVersions {
    /// The probes on `tools`' `PATH`.
    pub(crate) fn new(tools: Option<keitora_core::run::ToolEnv>) -> MachineVersions {
        MachineVersions {
            tools,
            ..MachineVersions::default()
        }
    }

    fn cache(&self, cli: keitora_tasks::CliKind) -> &VersionCache {
        &self.caches[keitora_tasks::CliKind::ALL
            .iter()
            .position(|c| *c == cli)
            .unwrap_or(0)]
    }
}

/// The `PATH` a version is asked on, and its separator.
#[cfg(unix)]
fn version_base_path(
    guard: &FlowGuard,
    tools: Option<&keitora_core::run::ToolEnv>,
) -> (Option<String>, char) {
    match guard.live_flows().and_then(|l| l.probe_path()) {
        Some(path) => (Some(path), ':'),
        None => base_spawn_path(tools),
    }
}

/// The `PATH` a version is asked on, and its separator.
#[cfg(not(unix))]
fn version_base_path(
    _: &FlowGuard,
    tools: Option<&keitora_core::run::ToolEnv>,
) -> (Option<String>, char) {
    base_spawn_path(tools)
}

impl Versions for MachineVersions {
    /// The CLI through [`probe_cli_version`], on the app's own `PATH` (on Unix the live
    /// flows': a run on a given home never asks the machine's login shell).
    fn installed(
        &self,
        guard: &FlowGuard,
        cli: keitora_tasks::CliKind,
        exe: &str,
    ) -> Option<String> {
        let parse: fn(&str) -> Option<String> = match cli {
            keitora_tasks::CliKind::Codex => parse_codex_version_output,
            _ => update_model::parse_first_semver,
        };
        let (base, sep) = version_base_path(guard, self.tools.as_ref());
        let path = path_for_exe(exe, base.as_deref(), sep);
        cached_version_with(
            self.cache(cli),
            exe,
            path.as_deref(),
            Instant::now(),
            &|exe, path| probe_cli_version(exe, path, parse),
        )
    }

    fn invalidate(&self, cli: keitora_tasks::CliKind, exe: &str) {
        invalidate_version(self.cache(cli), exe);
    }
}

/// The app's machine reads for agent CLI updates, every one taken from the home: the
/// filtered registry (the last good one when it can't be read, so a skip never vanishes),
/// the active project's configured paths, the home's discovery, its user home for Codex's
/// `version.json`, and the injected fetch and version probe.
///
/// On real projects whose lanes launch agents, Claude and Codex are the lanes' own vetted
/// installs (the live launcher's answer for the saved path), so an update updates the
/// install the lanes run; and an update command naming a bare program names it by its
/// path instead (`npm` found on the app's `PATH`, skipping relative entries; Claude's own
/// updater as that install), since a live update types only absolute programs.
struct HomeProber {
    registry: Registry,
    last: Mutex<UserConfig>,
    discover: Discover,
    /// Where Codex keeps `version.json`.
    codex_home: Option<PathBuf>,
    fetch: Fetch,
    versions: Arc<dyn Versions>,
    /// The flow guard a version probe is handed.
    guard: Arc<FlowGuard>,
    /// On real projects whose lanes launch agents, the live launcher's executables.
    live_exe: Option<LiveExe>,
}

impl Prober for HomeProber {
    fn config(&self) -> UserConfig {
        match self.registry.load() {
            Ok(cfg) => {
                *lock(&self.last) = cfg.clone();
                cfg
            }
            Err(e) => {
                eprintln!("keitora-app: agent updates keep the last registry read: {e}");
                lock(&self.last).clone()
            }
        }
    }

    fn exe(&self, cli: keitora_tasks::CliKind, cfg: &UserConfig) -> Option<String> {
        if let Some(vetted) = self.live_exe.as_ref().and_then(|f| f(cli)) {
            // The lanes' own install; one the launcher refuses (or lanes that disagree) reads
            // as not found here, and a run says why.
            return vetted.ok().map(|p| p.to_string_lossy().into_owned());
        }
        let project = active_config(&self.registry.0, cfg);
        keitora_tasks::resolve_provider_path(cli, project.as_ref(), cfg)
            .filter(|p| !p.trim().is_empty())
            .or_else(|| (self.discover)(cli))
    }

    fn resolve(&self, exe: &str) -> String {
        std::fs::canonicalize(exe)
            .map(|p| {
                keitora_tasks::strip_extended_prefix_str(&p.to_string_lossy()).replace('\\', "/")
            })
            .unwrap_or_else(|_| exe.to_string())
    }

    fn is_file(&self, path: &str) -> bool {
        Path::new(path).is_file()
    }

    /// The platform's usual npm beside the install (`npm.cmd` on Windows), then an
    /// `npm.exe`.
    fn npm_candidates(&self, exe: &str, resolved: &str) -> Vec<String> {
        let usual = if cfg!(windows) { "npm.cmd" } else { "npm" };
        update_model::npm_candidates_named(exe, resolved, cfg!(windows), &[usual, "npm.exe"])
    }

    fn installed(&self, cli: keitora_tasks::CliKind, exe: &str) -> Option<String> {
        self.versions.installed(&self.guard, cli, exe)
    }

    fn invalidate(&self, cli: keitora_tasks::CliKind, exe: &str) {
        self.versions.invalidate(cli, exe);
    }

    /// Only where lanes launch agents and run flows: `npm` on the app's own `PATH` (never a
    /// relative entry, and refused when it installs elsewhere than the lanes' install
    /// `exe`: [`crate::flows::guard::LiveFlows::path_npm_for`]), and Claude's own updater as
    /// that install.
    fn absolute_program(
        &self,
        cli: keitora_tasks::CliKind,
        program: &str,
        exe: &str,
    ) -> Result<Option<String>, String> {
        let Some(live) = self.live_exe.as_ref().and(self.guard.live_flows()) else {
            return Ok(None);
        };
        if program == "npm" {
            let npm = live.path_npm_for(Path::new(exe))?;
            return Ok(npm.map(|p| p.to_string_lossy().into_owned()));
        }
        Ok((program == cli.spec().binary).then(|| exe.to_string()))
    }

    fn latest(&self, cli: keitora_tasks::CliKind) -> Option<String> {
        let version_json = || {
            let home = self.codex_home.as_ref()?;
            std::fs::read_to_string(home.join("version.json")).ok()
        };
        latest_with(cli, version_json, chrono::Utc::now(), &*self.fetch)
    }
}

/// The install of a CLI an update on this backend's live lanes targets, while they launch
/// agents ([`State::live_update_exe`]).
fn live_exe_of(state: Weak<State>) -> LiveExe {
    Arc::new(move |cli| state.upgrade()?.live_update_exe(cli))
}

/// One GET over the app's own blocking HTTP client (the npm registry or Antigravity's
/// release manifest); `None` on any failure. Sends no user data.
fn http_fetch(url: &str) -> Option<String> {
    static AGENT: OnceLock<ureq::Agent> = OnceLock::new();
    let agent = AGENT.get_or_init(|| {
        ureq::AgentBuilder::new()
            .timeout(Duration::from_secs(10))
            .user_agent(concat!("keitora-app/", env!("CARGO_PKG_VERSION")))
            .build()
    });
    agent
        .get(url)
        .set("Accept", "application/json")
        .call()
        .ok()?
        .into_string()
        .ok()
}

// ── Dependencies ─────────────────────────────────────────────────────────────

/// The pin in the home's registry, and herdr found as the pin (any path) or as the herdr
/// the Run settings name.
struct HomeHerdrConfig {
    registry: Registry,
    herdr_bin: Option<PathBuf>,
}

impl HerdrConfig for HomeHerdrConfig {
    fn pinned(&self) -> Option<PathBuf> {
        self.registry.load().ok()?.pty.herdr_bin
    }

    #[allow(clippy::disallowed_methods)] // the path from Registry::writable, checked
    fn set_pinned(&self, path: Option<PathBuf>) -> Result<(), String> {
        let registry = self.registry.writable()?;
        UserConfig::set_herdr_bin_at(registry, path).map_err(|e| e.to_string())
    }

    fn current_exe(&self) -> Option<PathBuf> {
        self.pinned()
            .or_else(|| self.herdr_bin.clone())
            .filter(|p| p.is_file())
    }
}

/// The herdr server's owner, while there is no server: herdr is missing when none is found,
/// a restart is ready and answers at once (the pin is what a server reads when it starts),
/// nothing runs and no session lives.
struct HomeDepsHost {
    config: Arc<HomeHerdrConfig>,
}

impl DepsHost for HomeDepsHost {
    fn herdr_missing(&self) -> bool {
        self.config.current_exe().is_none()
    }
    fn restart_ready(&self) -> bool {
        true
    }
    fn server_running(&self) -> bool {
        false
    }
    fn restart(&self) -> Result<(), String> {
        Ok(())
    }
    fn refresh_integration(&self) {}
    fn live_sessions(&self) -> usize {
        0
    }
}

/// Reads through to the disk; every write is refused.
pub(crate) struct ReadOnlyFs;

fn refused() -> io::Error {
    io::Error::new(io::ErrorKind::PermissionDenied, "read-only")
}

impl Fs for ReadOnlyFs {
    fn create_dir_all(&self, _: &Path) -> io::Result<()> {
        Err(refused())
    }
    fn rename(&self, _: &Path, _: &Path) -> io::Result<()> {
        Err(refused())
    }
    fn remove_dir_all(&self, _: &Path) -> io::Result<()> {
        Err(refused())
    }
    fn remove_file(&self, _: &Path) -> io::Result<()> {
        Err(refused())
    }
    fn list(&self, p: &Path) -> io::Result<Vec<PathBuf>> {
        RealFs.list(p)
    }
    fn write(&self, _: &Path, _: &[u8]) -> io::Result<()> {
        Err(refused())
    }
    fn read_to_string(&self, p: &Path) -> io::Result<String> {
        RealFs.read_to_string(p)
    }
    fn exists(&self, p: &Path) -> bool {
        RealFs.exists(p)
    }
    fn is_dir(&self, p: &Path) -> bool {
        RealFs.is_dir(p)
    }
    fn sha256(&self, p: &Path) -> io::Result<String> {
        RealFs.sha256(p)
    }
    fn set_executable(&self, _: &Path) -> io::Result<()> {
        Err(refused())
    }
    fn unpack_zip(&self, _: &Path, _: &Path, _: u64) -> Result<(), UnpackError> {
        Err(UnpackError::Io("read-only".into()))
    }
}

// ── Events ───────────────────────────────────────────────────────────────────

/// The services' events, decoded into the rail's and told to its subscribers, for as long
/// as the backend lives. Only decodes and pushes: never calls back into a service, so any
/// thread may emit.
pub(crate) struct SettingsSink(pub(crate) Weak<State>);

impl EmitSink for SettingsSink {
    fn emit(&self, event: &str, payload: serde_json::Value) {
        use keitora_core::agent_updates as au;
        use keitora_core::deps as d;
        let event = match event {
            d::STATUS_EVENT => decode(event, payload).map(Event::DepsStatus),
            d::PROGRESS_EVENT => decode(event, payload).map(Event::DepsProgress),
            au::STATUS_EVENT => decode(event, payload).map(Event::AgentUpdatesStatus),
            au::RUN_EVENT => decode(event, payload).map(Event::AgentUpdateRun),
            au::STOP_EVENT => decode(event, payload).map(Event::AgentUpdateStop),
            au::RESTART_EVENT => decode(event, payload).map(Event::AgentUpdateRestart),
            au::PROMPT_EVENT => prompt_event(event, payload),
            _ => None,
        };
        if let (Some(event), Some(state)) = (event, self.0.upgrade()) {
            state.send(event);
        }
    }
}

// ── The settings calls ───────────────────────────────────────────────────────

/// `spec` without any of `inherited` (the names of the app's own variables) that a herdr
/// call never sees: `HERDR_*` and `KEITORA_PERF_*`, case ignored. A probe of the home's
/// herdr or the live one (or of git) then never reaches a server through a socket path
/// the app was started with.
fn without_herdr_vars(spec: &ProcSpec, inherited: impl IntoIterator<Item = String>) -> ProcSpec {
    let mut spec = spec.clone();
    for name in inherited {
        if crate::server::herdr::is_stripped_var(&name) && !spec.env_remove.contains(&name) {
            spec.env_remove.push(name);
        }
    }
    spec
}

/// The names of the variables in `env`.
fn var_names(env: &keitora_core::run::SpawnEnv) -> Vec<String> {
    env.names()
        .map(|k| k.to_string_lossy().into_owned())
        .collect()
}

/// A [`Proc`] whose every run drops the inherited herdr variables (see
/// [`without_herdr_vars`]) before `inner` spawns it.
pub(crate) struct StrippedProc<P> {
    inner: P,
    /// The names of the variables a child would inherit.
    inherited: Vec<String>,
}

impl<P: Proc> StrippedProc<P> {
    /// Over `inner`, whose children inherit `env`.
    pub(crate) fn over(inner: P, env: &keitora_core::run::SpawnEnv) -> Self {
        Self {
            inner,
            inherited: var_names(env),
        }
    }
}

impl<P: Proc> Proc for StrippedProc<P> {
    fn run(
        &self,
        spec: &ProcSpec,
        timeout: Duration,
        on_line: &mut dyn FnMut(&str),
    ) -> Result<ProcOutput, ProcError> {
        let spec = without_herdr_vars(spec, self.inherited.iter().cloned());
        self.inner.run(&spec, timeout, on_line)
    }
}

/// What the settings services run through; the production set, or fakes in tests.
pub(crate) struct SettingsParts {
    /// Runs `--version` on herdr and git.
    pub probe_proc: Box<dyn Proc>,
    /// The network, process runner and files an install runs through; `None`: nothing is
    /// ever installed.
    pub installer: Option<Installer>,
    pub fetch: Fetch,
    pub versions: Arc<dyn Versions>,
    pub platform: Option<Platform>,
    /// Run the agent update check schedule.
    pub schedule: bool,
    /// The update pane, once the home's sessions can host one (empty in production
    /// until then).
    pub pane: PaneCell,
}

impl SettingsParts {
    /// The real probes, network and installer, the check schedule on.
    pub(crate) fn production(host: &crate::real::HostEnv) -> SettingsParts {
        SettingsParts {
            probe_proc: Box::new(StrippedProc::over(RealProc, &host.spawn)),
            installer: Some(Installer {
                net: Box::new(crate::deps_net::HttpNet::new()),
                proc_: Box::new(StrippedProc::over(RealProc, &host.spawn)),
                fs: Box::new(RealFs),
            }),
            fetch: Arc::new(http_fetch),
            versions: Arc::new(MachineVersions::new(host.tools.clone())),
            platform: Platform::current(),
            schedule: true,
            pane: PaneCell::default(),
        }
    }
}

/// Why a dependency call has no service: the home names no Keitora home to install into.
const NO_KEITORA_HOME: &str = "the dependency setup needs a Keitora home, and this one names none";

/// The settings drawer's services over one home.
pub(crate) struct Settings {
    worker: Worker,
    updates: Arc<AgentUpdates>,
    deps: Option<DepsService>,
    registry: Registry,
    discover: Discover,
    /// Where the home finds tools (its discovery's misses are forgotten through it).
    tools: Tools,
    /// The update pane, once there is one.
    pane: PaneCell,
    /// The backend, for its running sessions.
    state: Weak<State>,
    /// Dropping it (with the backend) ends the check schedule.
    _stop_schedule: Option<mpsc::Sender<()>>,
}

impl Settings {
    /// Wait for the settings worker to finish what is queued (the first dependency
    /// refresh, which reads the registry, among it): for tests, before the home goes.
    #[cfg(test)]
    pub(crate) fn quiesce(&self) {
        let _ = futures::executor::block_on(self.worker.run(|| Ok(())));
        // Then an install or deferred restart a job started: they write the pin and read
        // the registry. Bounded, so a run stuck on a fake can't hang the test's teardown.
        const LIMIT: Duration = Duration::from_secs(30);
        if let Some(deps) = &self.deps {
            // Waited for even while the test unwinds; failed on only when it doesn't, as a
            // second panic would abort the whole test binary.
            if !deps.wait_idle(LIMIT) && !std::thread::panicking() {
                panic!("a dependency run was still going (or had panicked) {LIMIT:?} into the test's teardown");
            }
        }
    }

    /// The services over `view` and `tools`, the dependency service's children inheriting
    /// `env`.
    pub(crate) fn new(
        view: RegistryView,
        tools: Tools,
        env: Vec<(String, String)>,
        state: Weak<State>,
        guard: Arc<FlowGuard>,
        parts: SettingsParts,
    ) -> Settings {
        let registry = Registry(view);
        let discover = tools.discover();
        let sink: Arc<dyn EmitSink> = Arc::new(SettingsSink(state.clone()));
        let prober = Arc::new(HomeProber {
            registry: registry.clone(),
            last: Mutex::new(UserConfig::default()),
            discover: Arc::clone(&discover),
            codex_home: tools.codex_home(),
            fetch: parts.fetch,
            versions: parts.versions,
            guard: Arc::clone(&guard),
            live_exe: Some(live_exe_of(state.clone())),
        });
        let home = tools.user_home().map(|h| h.to_string_lossy().into_owned());
        let updates = Arc::new(AgentUpdates::new(
            Box::new(Arc::clone(&prober)),
            Arc::clone(&sink),
            home,
        ));
        let deps = match &tools.keitora_home {
            Some(keitora_home) => {
                let config = Arc::new(HomeHerdrConfig {
                    registry: registry.clone(),
                    herdr_bin: tools.herdr_bin.clone(),
                });
                Some(DepsService::new(DepsParts {
                    host: Arc::new(HomeDepsHost {
                        config: Arc::clone(&config),
                    }),
                    floor: Arc::new(FloorSlot::new()),
                    probe_proc: parts.probe_proc,
                    read_fs: Box::new(ReadOnlyFs),
                    installer: parts.installer,
                    sink,
                    platform: parts.platform,
                    ctx: DepsContext {
                        keitora_home: keitora_home.clone(),
                        home: tools.user_home.clone(),
                        env,
                        release_build: !cfg!(debug_assertions),
                        app_version: env!("CARGO_PKG_VERSION").to_string(),
                        config: Box::new(config),
                        prober: Box::new(prober),
                    },
                }))
            }
            None => None,
        };
        let stop = parts
            .schedule
            .then(|| spawn_schedule(Arc::downgrade(&updates)));
        let (worker, _thread) = Worker::spawn("keitora-settings");
        // Read the pin and the herdr in use once at startup, so
        // the first status already shows them (quietly: nobody has read one yet).
        if let Some(d) = deps.clone() {
            drop(worker.run(move || {
                d.refresh();
                Ok(())
            }));
        }
        Settings {
            worker,
            updates,
            deps,
            registry,
            discover,
            tools,
            pane: parts.pane,
            state,
            _stop_schedule: stop,
        }
    }

    /// The update tracker.
    pub(crate) fn updates(&self) -> Arc<AgentUpdates> {
        Arc::clone(&self.updates)
    }

    fn deps(&self) -> Result<DepsService, BackendError> {
        self.deps
            .clone()
            .ok_or_else(|| BackendError::Unavailable(NO_KEITORA_HOME.into()))
    }

    /// The registry a settings write changes, once it round-trips.
    fn writable(&self) -> Result<PathBuf, BackendError> {
        self.registry
            .writable()
            .map(Path::to_path_buf)
            .map_err(BackendError::Unavailable)
    }

    fn on_worker<T: Send + 'static>(
        &self,
        f: impl FnOnce() -> Result<T, BackendError> + Send + 'static,
    ) -> BackendFuture<T> {
        self.worker.run(f)
    }

    /// Run `f` with the dependency service on the worker; `Unavailable` without one.
    fn with_deps<T: Send + 'static>(
        &self,
        f: impl FnOnce(DepsService) -> Result<T, BackendError> + Send + 'static,
    ) -> BackendFuture<T> {
        match self.deps() {
            Ok(d) => self.on_worker(move || f(d)),
            Err(e) => ready(Err(e)),
        }
    }

    // ── Dependencies ──

    /// On the worker: a snapshot reads the registry for the pin.
    pub(crate) fn deps_status(&self) -> BackendFuture<DepsStatus> {
        self.with_deps(|d| map(&d.snapshot()))
    }

    pub(crate) fn deps_recheck(&self) -> BackendFuture<DepsStatus> {
        self.with_deps(|d| map(&d.recheck()))
    }

    pub(crate) fn deps_doctor(&self) -> BackendFuture<Vec<DoctorRow>> {
        self.with_deps(|d| map(&d.doctor()))
    }

    pub(crate) fn deps_details(&self) -> BackendFuture<String> {
        ready(self.deps().map(|d| d.details_report()))
    }

    pub(crate) fn deps_install(
        &self,
        tier: Option<DepsTier>,
        confirm_overwrite: bool,
    ) -> BackendFuture<()> {
        let r = self.deps().and_then(|d| {
            let tier: Option<Tier> = tier.map(|t| map(&t)).transpose()?;
            d.start_install(tier, confirm_overwrite)
                .map_err(|e| match e {
                    InstallError::Unavailable => BackendError::Unavailable(e.to_string()),
                    InstallError::Refused(why) => BackendError::Invalid(why),
                })
        });
        ready(r)
    }

    pub(crate) fn deps_snooze_upgrade(&self) -> BackendFuture<()> {
        ready(self.deps().map(|d| d.snooze_prompt()))
    }

    /// Pin a herdr at any path (validated by its `--version` first), or clear the pin.
    pub(crate) fn deps_set_herdr_bin(&self, path: Option<String>) -> BackendFuture<DepsStatus> {
        if let Some(why) = keitora_surfaces::rules::herdr_path_refusal(path.as_deref()) {
            return ready(Err(BackendError::Invalid(why)));
        }
        self.with_deps(move |d| {
            let snap = d
                .set_herdr_bin(path.map(PathBuf::from))
                .map_err(BackendError::Invalid)?;
            map(&snap)
        })
    }

    /// Refused: no herdr server runs on this backend yet, so nothing waits on a restart.
    pub(crate) fn deps_restart_to_finish(&self) -> BackendFuture<DepsStatus> {
        ready(Err(BackendError::Unavailable(
            "no herdr server runs here yet".into(),
        )))
    }

    // ── Providers and agent updates ──

    /// Each provider's availability for the active project: configured, or found by the
    /// home's discovery. Claude always.
    pub(crate) fn available_providers(&self) -> BackendFuture<ByCli<bool>> {
        let (registry, discover) = (self.registry.clone(), Arc::clone(&self.discover));
        let machine = self.tools.machine_tools().cloned();
        self.on_worker(move || {
            // A CLI installed since the last miss shows at once.
            if let Some(tools) = &machine {
                tools.forget_misses();
            }
            let user = registry.load().map_err(BackendError::Failed)?;
            let project = active_config(&registry.0, &user);
            let found =
                cli_availability_with(&user, project.as_ref(), |cli| discover(cli).is_some());
            Ok(ByCli::from_fn(|cli| {
                tasks_cli(cli).is_ok_and(|c| found.get(&c).copied().unwrap_or(false))
            }))
        })
    }

    pub(crate) fn agent_updates_status(&self) -> BackendFuture<AgentUpdatesSnapshot> {
        ready(map(&self.updates.snapshot()))
    }

    pub(crate) fn agent_updates_check(&self, force: bool) -> BackendFuture<AgentUpdatesSnapshot> {
        let updates = Arc::clone(&self.updates);
        self.on_worker(move || map(&updates.check(force)))
    }

    /// Save `version` as `cli`'s skipped release in the home's registry, then
    /// re-assess it.
    pub(crate) fn agent_update_skip(
        &self,
        cli: CliKind,
        version: &str,
    ) -> BackendFuture<AgentUpdatesSnapshot> {
        let (path, cli) = match self.writable().and_then(|p| Ok((p, tasks_cli(cli)?))) {
            Ok(v) => v,
            Err(e) => return ready(Err(e)),
        };
        let (updates, version) = (Arc::clone(&self.updates), version.to_string());
        self.on_worker(move || {
            #[allow(clippy::disallowed_methods)] // the path from writable(), checked
            UserConfig::modify_at(&path, |c| *c.updates.skipped_mut(cli) = Some(version))
                .map_err(|e| BackendError::Failed(e.to_string()))?;
            map(&updates.skip_changed(cli))
        })
    }

    /// Save the check interval as given in the home's registry; the schedule re-reads it.
    pub(crate) fn set_agent_update_check_hours(&self, hours: u32) -> BackendFuture<()> {
        let path = match self.writable() {
            Ok(p) => p,
            Err(e) => return ready(Err(e)),
        };
        self.on_worker(move || {
            #[allow(clippy::disallowed_methods)] // the path from writable(), checked
            let saved = UserConfig::modify_at(&path, |c| c.updates.agent_check_hours = Some(hours));
            saved.map_err(|e| BackendError::Failed(e.to_string()))
        })
    }

    /// The sessions stopped for `cli`'s update and its running ones, handed back for a
    /// restart.
    pub(crate) fn agent_update_restart(&self, cli: CliKind) -> BackendFuture<Vec<UpdateSession>> {
        let cli = match tasks_cli(cli) {
            Ok(c) => c,
            Err(e) => return ready(Err(e)),
        };
        let (updates, state) = (Arc::clone(&self.updates), self.state.clone());
        self.on_worker(move || {
            let live = state
                .upgrade()
                .map(|s| s.live_sessions(cli))
                .unwrap_or_default();
            map(&updates.restart(cli, &live))
        })
    }

    /// Start `cli`'s update in the update pane, on the worker.
    pub(crate) fn agent_update_run(&self, cli: CliKind) -> BackendFuture<RunPlan> {
        let cli = match tasks_cli(cli) {
            Ok(c) => c,
            Err(e) => return ready(Err(e)),
        };
        let (updates, pane, state) = (
            Arc::clone(&self.updates),
            Arc::clone(&self.pane),
            self.state.clone(),
        );
        self.on_worker(move || {
            let state = state.upgrade().ok_or_else(crate::real::stopped)?;
            map(&agent_update::run(&state, &updates, &pane, cli)?)
        })
    }

    /// End the run and close the update pane; nothing to refuse.
    pub(crate) fn agent_update_close(&self) -> BackendFuture<()> {
        let (updates, pane) = (Arc::clone(&self.updates), Arc::clone(&self.pane));
        self.on_worker(move || agent_update::close(&updates, &pane))
    }
}

impl Drop for Settings {
    /// A watched run ends with the backend, and its pane closes.
    fn drop(&mut self) {
        if let Err(e) = agent_update::close(&self.updates, &self.pane) {
            eprintln!("keitora-app: closing the update pane: {e:?}");
        }
    }
}

/// Run the check schedule on its own thread until the backend (and with it the stop
/// sender) goes or the tracker does.
fn spawn_schedule(updates: Weak<AgentUpdates>) -> mpsc::Sender<()> {
    let (stop, stopped) = mpsc::channel::<()>();
    let spawned = std::thread::Builder::new()
        .name("keitora-agent-updates".into())
        .spawn(move || {
            let sleep = |d: Duration| {
                matches!(
                    stopped.recv_timeout(d),
                    Err(mpsc::RecvTimeoutError::Timeout)
                )
            };
            // Hold the tracker only while it runs; the first wait comes before any check.
            if !sleep(Duration::ZERO) {
                return;
            }
            if let Some(updates) = updates.upgrade() {
                run_schedule(&updates, &|| true, &sleep);
            }
        });
    if let Err(e) = spawned {
        eprintln!("keitora-app: couldn't start the agent update checks: {e}");
    }
    stop
}

/// `cli` as the core's provider.
pub(crate) fn tasks_cli(cli: CliKind) -> Result<keitora_tasks::CliKind, BackendError> {
    keitora_tasks::CliKind::from_name(cli.as_str())
        .ok_or_else(|| BackendError::Failed(format!("{} is not a provider", cli.as_str())))
}

/// A core value as the rail's; a value that doesn't map fails the call.
fn map<T: DeserializeOwned>(v: &impl serde::Serialize) -> Result<T, BackendError> {
    map_one(v).ok_or_else(|| BackendError::Failed("a settings value the rail can't read".into()))
}

fn ready<T: Send + 'static>(r: Result<T, BackendError>) -> BackendFuture<T> {
    future::ready(r).boxed()
}

#[cfg(test)]
mod tests {
    /// A settings-named agents folder is the only place the CLIs are looked for: one
    /// missing there is missing, whatever the machine has installed.
    #[test]
    fn an_agents_folder_setting_never_falls_back_to_machine_discovery() {
        let tmp = tempfile::tempdir().unwrap();
        let bin = tmp.path().join("agents");
        std::fs::create_dir_all(&bin).unwrap();
        let exe = if cfg!(windows) {
            "claude.exe"
        } else {
            "claude"
        };
        std::fs::write(bin.join(exe), "").unwrap();
        // The run's machine discovery would find Codex, and would ask the login shell.
        let machine = tmp.path().join("machine");
        std::fs::create_dir_all(&machine).unwrap();
        for name in ["codex", "codex.cmd"] {
            std::fs::write(machine.join(name), "").unwrap();
        }
        let asked = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let flag = std::sync::Arc::clone(&asked);
        let login = machine.to_string_lossy().into_owned();
        let tool_env = keitora_core::run::ToolEnv::from_parts(
            Some(machine.clone().into_os_string()),
            None,
            None,
            None,
            move || {
                flag.store(true, std::sync::atomic::Ordering::SeqCst);
                Some(login.clone())
            },
        );
        let tools = super::Tools {
            discover: super::Discovery::Only(bin.clone()),
            tool_env: Some(tool_env),
            ..super::Tools::default()
        };
        let discover = tools.discover();
        assert_eq!(
            discover(keitora_tasks::CliKind::Claude).map(std::path::PathBuf::from),
            Some(bin.join(exe))
        );
        assert_eq!(discover(keitora_tasks::CliKind::Codex), None);
        assert_eq!(discover(keitora_tasks::CliKind::Antigravity), None);
        tools.forget_misses();
        assert!(
            !asked.load(std::sync::atomic::Ordering::SeqCst),
            "the run's machine discovery is untouched"
        );
    }

    use super::*;

    fn bogus_parent() -> Vec<String> {
        [
            "HERDR_SOCKET_PATH",
            "HERDR_CONFIG_PATH",
            "herdr_socket_path",
            "KEITORA_PERF_LOG",
            "PATH",
            "KEITORA_HOME",
        ]
        .map(String::from)
        .to_vec()
    }

    /// The variables `spec`'s built command removes, as the parent spelled them.
    fn removed(spec: &ProcSpec) -> Vec<String> {
        spec.command()
            .get_envs()
            .filter(|(_, v)| v.is_none())
            .map(|(k, _)| k.to_string_lossy().into_owned())
            .collect()
    }

    #[test]
    fn a_probe_s_command_removes_every_inherited_herdr_variable() {
        let spec = without_herdr_vars(&ProcSpec::new("herdr", &["--version"]), bogus_parent());
        let gone = removed(&spec);
        for name in [
            "HERDR_SOCKET_PATH",
            "HERDR_CONFIG_PATH",
            "herdr_socket_path",
            "KEITORA_PERF_LOG",
        ] {
            assert!(
                gone.iter().any(|k| k.eq_ignore_ascii_case(name)),
                "{name}: {gone:?}"
            );
        }
        // Nothing else: the probe still finds herdr and git on the PATH.
        for kept in ["PATH", "KEITORA_HOME"] {
            assert!(
                spec.command()
                    .get_envs()
                    .all(|(k, _)| !k.eq_ignore_ascii_case(kept)),
                "{kept}"
            );
        }
    }

    #[test]
    fn a_probe_keeps_what_it_already_removes_and_sets() {
        let mut spec = ProcSpec::new("git", &["--version"]);
        spec.env_remove.push("HERDR_SOCKET_PATH".into());
        spec.env_set.push(("LANG".into(), "C".into()));
        let spec = without_herdr_vars(&spec, bogus_parent());
        assert_eq!(
            spec.env_remove
                .iter()
                .filter(|k| *k == "HERDR_SOCKET_PATH")
                .count(),
            1,
            "{:?}",
            spec.env_remove
        );
        assert_eq!(spec.env_set, [("LANG".to_string(), "C".to_string())]);
    }

    /// Records each spec it is asked to run; never spawns.
    #[derive(Default)]
    struct Recorder(Mutex<Vec<ProcSpec>>);

    impl Proc for Recorder {
        fn run(
            &self,
            spec: &ProcSpec,
            _: Duration,
            _: &mut dyn FnMut(&str),
        ) -> Result<ProcOutput, ProcError> {
            self.0.lock().unwrap().push(spec.clone());
            Ok(ProcOutput::default())
        }
    }

    #[test]
    fn the_probe_proc_strips_before_every_run() {
        let proc = StrippedProc {
            inner: Recorder::default(),
            inherited: bogus_parent(),
        };
        for exe in ["herdr", "git"] {
            proc.run(
                &ProcSpec::new(exe, &["--version"]),
                Duration::from_secs(1),
                &mut |_| {},
            )
            .unwrap();
        }
        let runs = proc.inner.0.lock().unwrap();
        assert_eq!(runs.len(), 2);
        for spec in runs.iter() {
            let gone = removed(spec);
            for name in ["HERDR_SOCKET_PATH", "HERDR_CONFIG_PATH", "KEITORA_PERF_LOG"] {
                assert!(gone.iter().any(|k| k == name), "{name}: {gone:?}");
            }
        }
    }
}
