//! The app's session-hook writer: keeps the shown project's worktrees carrying the
//! hooks its agents report through, beside any other Keitora writing the same files.
//!
//! It only fills gaps ([`keitora_core::hooks::fill`]), so it never undoes the desktop
//! app's entries. It writes the shown project's worktree files and the global Antigravity
//! files the Run settings name, with the `keitora` binaries the registry, the app and the
//! children's `PATH` give. It runs on its own thread, never the backend's worker or the UI
//! thread: a pass at start, one on every project switch, and one per period, which costs a
//! registry read when nothing changed.

use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, RecvTimeoutError};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use keitora_core::hooks::claude::KeitoraBinSources;
use keitora_core::hooks::fill::{fill_worktree_hooks, AgyTargets, HookEnv};
use keitora_tasks::{Config, PathRoots, UserConfig};

use crate::real::HostEnv;
use crate::registry_view::RegistryView;
use crate::sessions::HookLive;

/// The live binaries and global files, looked up once, on the writer's thread.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct LivePaths {
    pub app_cli: Option<String>,
    pub on_path: Option<String>,
    /// `None` when there is no home, or the user opted out of agent integration.
    pub agy: Option<AgyTargets>,
}

impl LivePaths {
    /// The real ones on the machine `host` describes: the CLI shipped beside this app
    /// (never a dev or translocated build's), `keitora` on the children's PATH, and the
    /// user's global Antigravity files unless the settings turn agent integration off.
    pub(crate) fn from_host(host: &HostEnv) -> LivePaths {
        let agy = host
            .user_home
            .clone()
            .filter(|_| !host.no_agent_integration)
            .map(|home| AgyTargets {
                hooks_file: keitora_core::hooks::antigravity::hooks_file_in(
                    &home,
                    host.antigravity_config.clone().map(PathBuf::into_os_string),
                ),
                trust_file: keitora_core::hooks::trust::settings_file(&home),
            });
        LivePaths {
            agy,
            ..LivePaths::binaries(host)
        }
    }

    /// [`LivePaths::from_host`] looked up again on every call, for the writers that ask per
    /// pass.
    pub(crate) fn lookup(host: &HostEnv) -> HookLive {
        let host = host.clone();
        Arc::new(move || LivePaths::from_host(&host))
    }

    /// The live `keitora` binaries alone (the shipped CLI and the one `host` finds on PATH),
    /// with no Antigravity targets.
    pub(crate) fn binaries(host: &HostEnv) -> LivePaths {
        let shipped = shipped_cli();
        let on_path = crate::real::keitora_on_path(&host.spawn, host.login_tools());
        let text = |p: PathBuf| p.to_string_lossy().into_owned();
        LivePaths {
            on_path: ours_on_path(cfg!(target_os = "macos"), shipped.as_deref(), on_path).map(text),
            app_cli: shipped.map(text),
            agy: None,
        }
    }
}

/// The `keitora` a hook runs for the one `on_path`: on a Mac (`mac`) the `shipped` one, since
/// no installer puts ours on `PATH` there and a login shell may put another program of that
/// name first. Elsewhere, and in a build that ships none, `on_path` itself.
pub(crate) fn ours_on_path(
    mac: bool,
    shipped: Option<&Path>,
    on_path: Option<PathBuf>,
) -> Option<PathBuf> {
    match shipped {
        Some(ours) if mac => on_path.map(|_| ours.to_path_buf()),
        _ => on_path,
    }
}

/// The CLI shipped beside this app's exe; `None` in a dev or translocated build, whose
/// sibling CLI must never reach a hook or PATH.
#[allow(clippy::disallowed_methods)] // the app's own CLI, named here and only here
pub fn shipped_cli() -> Option<PathBuf> {
    let exe = std::env::current_exe().ok()?;
    if cfg!(debug_assertions) || keitora_core::hooks::claude::exe_is_untrusted_for_bundled_cli(&exe)
    {
        return None;
    }
    keitora_core::run::tools::bundled_cli(&exe)
}

/// The writer's timing and its live lookups (tests inject both).
pub(crate) struct HookParts {
    /// Between passes when nothing asks for one.
    pub period: Duration,
    /// How long an entry must stay gone before it is replaced.
    pub gone_wait: Duration,
    pub live: HookLive,
}

impl HookParts {
    /// The desktop writer's cadence, its live lookups on the machine `host` describes.
    pub(crate) fn production(host: &HostEnv) -> HookParts {
        HookParts {
            period: Duration::from_secs(30),
            gone_wait: Duration::from_secs(60),
            live: LivePaths::lookup(host),
        }
    }
}

/// Every this many passes, one runs in full even when nothing it can see changed: a
/// binary a hook names can vanish without any file here changing.
pub(crate) const FULL_PASS_EVERY: u32 = 10;

/// One worktree as the fingerprint sees it.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Target {
    path: PathBuf,
    cli: keitora_tasks::CliKind,
    /// Its folder exists (one that appears later must be filled).
    exists: bool,
    /// Its hook files' modification times (a deleted or rewritten file must be refilled).
    claude: Option<std::time::SystemTime>,
    codex: Option<std::time::SystemTime>,
}

impl Target {
    fn of(path: &Path, cli: keitora_tasks::CliKind) -> Target {
        let modified = |p: PathBuf| std::fs::metadata(p).and_then(|m| m.modified()).ok();
        Target {
            path: path.to_path_buf(),
            cli,
            exists: path.is_dir(),
            claude: modified(path.join(".claude").join("settings.local.json")),
            codex: modified(path.join(".codex").join("hooks.json")),
        }
    }
}

/// One project's hook targets as last filled: a pass with the same ones and nothing
/// waiting to be replaced reads no worktree file (only their metadata).
#[derive(Debug, Clone, PartialEq, Eq)]
struct Fingerprint {
    key: String,
    targets: Vec<Target>,
    sources: KeitoraBinSources,
}

/// The writer's memory between passes.
#[derive(Debug, Default)]
pub(crate) struct PassState {
    last: Option<Fingerprint>,
    /// When a pass first saw an entry gone that it left alone, in the last pass's project.
    gone_since: Option<Instant>,
    /// Passes since the last full one.
    since_full: u32,
}

impl PassState {
    /// Whether the next pass should look the live binaries up again first: a full pass
    /// is due, or a gone entry is about to be replaced (its replacement must not be a
    /// binary that has gone too).
    pub(crate) fn wants_rediscover(&self, now: Instant, gone_wait: Duration) -> bool {
        self.since_full + 1 >= FULL_PASS_EVERY
            || self
                .gone_since
                .is_some_and(|t| now.duration_since(t) >= gone_wait)
    }
}

/// What one pass did.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) struct PassOutcome {
    /// Worktrees whose folders exist and were filled (0 when skipped).
    pub filled: usize,
    /// Nothing changed since the last pass.
    pub skipped: bool,
}

/// The `keitora` binaries a hook in `pc` may run: the project's and registry's override,
/// the app's own CLI and the one on PATH. What a pass embeds, and what the health checks
/// resolve. A `~` in an override expands under `roots`.
pub(crate) fn bin_sources(
    live: &LivePaths,
    pc: &keitora_tasks::ProjectConfig,
    user: &UserConfig,
    roots: &PathRoots,
) -> KeitoraBinSources {
    KeitoraBinSources {
        override_path: keitora_tasks::resolve_keitora_path(Some(pc), user, roots),
        app_cli: live.app_cli.clone(),
        on_path: live.on_path.clone(),
    }
}

/// One pass over the shown project of `view`, at `now`.
pub(crate) fn run_pass(
    view: &RegistryView,
    live: &LivePaths,
    gone_wait: Duration,
    state: &mut PassState,
    now: Instant,
) -> PassOutcome {
    let Ok(user) = view.load() else {
        return PassOutcome::default();
    };
    let Some(key) = user.active.clone() else {
        return PassOutcome::default();
    };
    let Some(pc) = view.project_config(&key) else {
        return PassOutcome::default();
    };
    let sources = bin_sources(live, &pc, &user, view.roots());
    let Ok(worktrees) = Config::from_project(pc).resolved_worktrees_with(&user) else {
        return PassOutcome::default();
    };
    let agy = live.agy.clone();
    let print = Fingerprint {
        key: key.clone(),
        targets: worktrees
            .iter()
            .map(|w| Target::of(&w.path, w.cli))
            .collect(),
        sources: sources.clone(),
    };
    // Another project's gone entries start no clock here.
    if state.last.as_ref().is_some_and(|l| l.key != key) {
        state.gone_since = None;
    }
    state.since_full += 1;
    let due = state.since_full >= FULL_PASS_EVERY;
    if !due && state.gone_since.is_none() && state.last.as_ref() == Some(&print) {
        return PassOutcome {
            filled: 0,
            skipped: true,
        };
    }
    state.since_full = 0;
    let replace_gone = state
        .gone_since
        .is_some_and(|t| now.duration_since(t) >= gone_wait);
    let env = HookEnv {
        sources,
        agy,
        replace_gone,
        windows: cfg!(windows),
    };
    let (mut pending, mut filled) = (false, 0);
    // A worktree whose folder is missing is skipped (a fill never creates one).
    for wt in worktrees.iter().filter(|w| w.path.is_dir()) {
        pending |= fill_worktree_hooks(&wt.path, wt.cli, &env).gone_pending;
        filled += 1;
    }
    state.gone_since = match (pending, state.gone_since) {
        (false, _) => None,
        (true, Some(seen)) if !replace_gone => Some(seen),
        (true, _) => Some(now),
    };
    // What the fills left on disk, so the next pass compares against it.
    state.last = Some(Fingerprint {
        targets: worktrees
            .iter()
            .map(|w| Target::of(&w.path, w.cli))
            .collect(),
        ..print
    });
    PassOutcome {
        filled,
        skipped: false,
    }
}

/// Why a one-worktree fill was refused: the writer's scope is the
/// shown project.
pub(crate) const FILL_NOT_SHOWN: &str = "Keitora fills hooks only in the project it shows";

/// Fill one worktree's hooks as a writer pass would, for the health repairs: the same
/// binary sources and fill (gaps only, never undoing an entry), and only a worktree of the
/// shown project, the writer's own scope. `project` is a resolved project name.
/// `Ok(false)`: nothing to fill (no such worktree, or its folder is missing).
pub(crate) fn fill_one(
    view: &RegistryView,
    live: &LivePaths,
    project: &str,
    worktree: &str,
) -> Result<bool, &'static str> {
    let Ok(user) = view.load() else {
        return Ok(false);
    };
    let found = user
        .projects
        .keys()
        .filter_map(|key| Some((key.clone(), view.project_config(key)?)))
        .find(|(_, pc)| pc.project.name == project);
    let Some((key, pc)) = found else {
        return Ok(false);
    };
    if user.active.as_deref() != Some(&key) {
        return Err(FILL_NOT_SHOWN);
    }
    let sources = bin_sources(live, &pc, &user, view.roots());
    let Ok(worktrees) = Config::from_project(pc).resolved_worktrees_with(&user) else {
        return Ok(false);
    };
    let Some(wt) = worktrees
        .iter()
        .find(|w| w.name == worktree && w.path.is_dir())
    else {
        return Ok(false);
    };
    let env = HookEnv {
        sources,
        agy: live.agy.clone(),
        replace_gone: false,
        windows: cfg!(windows),
    };
    fill_worktree_hooks(&wt.path, wt.cli, &env);
    Ok(true)
}

/// Why a launch's fill found no `keitora` for its hooks to run.
pub(crate) const FILL_NO_BIN: &str =
    "no keitora binary was found (on PATH, in [cli].path, or beside the app)";
/// Why a launch's fill left an entry naming a gone `keitora` in place.
pub(crate) const FILL_GONE: &str = "a Keitora hook names a keitora binary that is gone";
/// What a launch's fill ([`fill_for_launch`]) fills: the worktree at `dir`, running `cli`,
/// of the project registered as `key`, whose registry entry the launch already read
/// (`read`; `None`: the fill reads it itself).
pub(crate) struct LaunchFill<'a> {
    pub(crate) key: &'a str,
    pub(crate) dir: &'a Path,
    pub(crate) cli: keitora_tasks::CliKind,
    pub(crate) read: Option<&'a crate::real::ProjectRead>,
}

/// Fill the hooks of a launch's worktree (`launch`), before its agent starts: with the
/// writer's own binary sources and fill (gaps only, never
/// rewriting a live entry), for that one worktree of any project (a launched lane need not
/// be in the shown one). An entry naming a `keitora` that is gone is replaced at once, as
/// the writer's pass replaces one once it has stayed gone: the agent starts now, and a gone
/// entry runs no hook. An Antigravity launch fills the global Antigravity files `live`
/// names instead (Keitora's hook key, and the worktree's workspace trust), as the desktop
/// app's launch does; with none named (the user opted out of agent integration) it writes
/// no global file and the agent starts without them, as there. No other launch touches a
/// global file. `Err`: why the agent would start without its hooks (the registry or a hook
/// file could not be read or written, or no `keitora` resolved), so the launch is refused.
pub(crate) fn fill_for_launch(
    view: &RegistryView,
    live: &LivePaths,
    launch: LaunchFill<'_>,
) -> Result<(), String> {
    let LaunchFill {
        key,
        dir,
        cli,
        read,
    } = launch;
    if !dir.is_dir() {
        return Err(format!("{} is not a folder", dir.display()));
    }
    let own;
    let (user, pc) = match read {
        Some((user, pc)) => (user, pc),
        None => {
            let user = view
                .load()
                .map_err(|e| format!("the registry could not be read: {e}"))?;
            let pc = view
                .project_config(key)
                .ok_or_else(|| format!("project {key}'s config could not be read"))?;
            own = (user, pc);
            (&own.0, &own.1)
        }
    };
    let env = HookEnv {
        sources: bin_sources(live, pc, user, view.roots()),
        agy: (cli == keitora_tasks::CliKind::Antigravity)
            .then(|| live.agy.clone())
            .flatten(),
        replace_gone: true,
        windows: cfg!(windows),
    };
    fill_checked(dir, cli, &env).map(|_| ())
}

/// One worktree's fill under `env`, checked the way a launch needs it: `Err` when a hook
/// file could not be read, parsed or written, when no `keitora` resolved for it, or when an
/// entry naming a gone `keitora` is still left. Shared by a launch's fill
/// ([`fill_for_launch`]) and the first run's ([`rewrite_all`]).
fn fill_checked(
    dir: &Path,
    cli: keitora_tasks::CliKind,
    env: &HookEnv,
) -> Result<keitora_core::hooks::fill::Filled, String> {
    use keitora_core::hooks::claude::FileWrite;
    let filled = fill_worktree_hooks(dir, cli, env);
    if filled.gone_pending {
        return Err(FILL_GONE.into());
    }
    let files = [
        (
            filled.claude_file,
            dir.join(".claude").join("settings.local.json"),
        ),
        (filled.codex_file, dir.join(".codex").join("hooks.json")),
        (
            filled.agy_hooks,
            env.agy
                .as_ref()
                .map(|a| a.hooks_file.clone())
                .unwrap_or_default(),
        ),
        (
            filled.agy_trust,
            env.agy
                .as_ref()
                .map(|a| a.trust_file.clone())
                .unwrap_or_default(),
        ),
    ];
    for (write, file) in files {
        match write {
            FileWrite::Failed => {
                return Err(format!(
                    "{} could not be read, parsed or written",
                    file.display()
                ))
            }
            FileWrite::Skipped => return Err(FILL_NO_BIN.into()),
            FileWrite::Written | FileWrite::Unchanged | FileWrite::NotApplicable => {}
        }
    }
    Ok(filled)
}

/// What a first-run rewrite of every worktree's hooks did.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct HookRewrite {
    /// Worktrees on disk that were filled (or already right).
    pub worktrees: usize,
    /// Hook files written (the rest already named a live binary).
    pub written: usize,
    /// Worktrees whose folder is missing: none is ever created.
    pub missing: usize,
    /// What couldn't be done, one line each (a project's config, a file, no binary).
    pub failed: Vec<String>,
    /// The global Antigravity file: `Some(true)` written, `Some(false)` unchanged, `None`
    /// not touched (opted out, or no Antigravity worktree and no file).
    pub agy: Option<bool>,
}

/// Bring the hooks of every worktree of every registered project, and the global
/// Antigravity file, up to date for this app, once, on the main identity's first start:
/// a launch's own fill ([`fill_checked`], gaps filled and every entry naming a gone
/// `keitora` replaced at once) over every worktree rather than one, with the global
/// Antigravity targets. A worktree whose folder is missing is skipped, never created.
/// Idempotent.
pub fn rewrite_all(home: &crate::real::Home) -> Result<HookRewrite, String> {
    rewrite_with(&home.view(), &LivePaths::from_host(home.host()))
}

/// [`rewrite_all`] for another crate's tests: over the registry at `registry`, with the live binaries and Antigravity hooks file given.
#[cfg(any(test, feature = "test-support"))]
pub fn rewrite_all_for_tests(
    registry: &Path,
    app_cli: Option<String>,
    on_path: Option<String>,
    agy_hooks: Option<PathBuf>,
) -> Result<HookRewrite, String> {
    let live = LivePaths {
        app_cli,
        on_path,
        agy: agy_hooks.map(|hooks_file| AgyTargets {
            trust_file: hooks_file.with_file_name("trust.json"),
            hooks_file,
        }),
    };
    let view = RegistryView::at(registry.to_path_buf());
    rewrite_with(&view, &live)
}

/// The rewrite over `view`'s registry, with `live`'s binaries and global Antigravity
/// targets.
pub(crate) fn rewrite_with(view: &RegistryView, live: &LivePaths) -> Result<HookRewrite, String> {
    use keitora_core::hooks::claude::FileWrite;
    let user = view.load()?;
    let mut out = HookRewrite::default();
    let mut agy_seen = None;
    let written = |w: FileWrite| usize::from(w == FileWrite::Written);
    for key in user.projects.keys() {
        let Some(pc) = view.project_config(key) else {
            out.failed
                .push(format!("{key}: its config can't be resolved"));
            continue;
        };
        let env = HookEnv {
            sources: bin_sources(live, &pc, &user, view.roots()),
            agy: live.agy.clone(),
            replace_gone: true,
            windows: cfg!(windows),
        };
        let worktrees = match Config::from_project(pc).resolved_worktrees_with(&user) {
            Ok(w) => w,
            Err(e) => {
                out.failed.push(format!("{key}: {e}"));
                continue;
            }
        };
        for wt in worktrees {
            if !wt.path.is_dir() {
                out.missing += 1;
                continue;
            }
            out.worktrees += 1;
            match fill_checked(&wt.path, wt.cli, &env) {
                Ok(f) => {
                    out.written += written(f.claude_file) + written(f.codex_file);
                    if f.agy_hooks != FileWrite::NotApplicable {
                        agy_seen = Some(f.agy_hooks == FileWrite::Written);
                    }
                }
                Err(e) => out.failed.push(format!("{key}/{}: {e}", wt.name)),
            }
        }
    }
    out.agy = agy_seen;
    // The global file outlives the worktrees that wrote it: one already there is brought
    // up to date even when no worktree runs Antigravity any more (never created for
    // nothing), with the binary every project shares (the registry's own override, never
    // one project's).
    if let (None, Some(agy)) = (agy_seen, &live.agy) {
        if agy.hooks_file.is_file() {
            let sources = KeitoraBinSources {
                override_path: keitora_tasks::resolve_keitora_path(None, &user, view.roots()),
                app_cli: live.app_cli.clone(),
                on_path: live.on_path.clone(),
            };
            let bin = keitora_core::hooks::claude::resolve_global_keitora_bin(&sources.runnable());
            match keitora_core::hooks::fill::fill_antigravity_file(
                &agy.hooks_file,
                cfg!(windows),
                bin.as_deref(),
                true,
            ) {
                FileWrite::Failed => out.failed.push(format!(
                    "{} could not be read, parsed or written",
                    agy.hooks_file.display()
                )),
                w => out.agy = Some(w == FileWrite::Written),
            }
        }
    }
    Ok(out)
}

pub(crate) enum Msg {
    Kick,
    Stop,
}

/// How long dropping the writer waits for its thread (a pass, or the live lookup's login
/// shell on unix) before leaving it to finish alone.
const STOP_WAIT: Duration = Duration::from_secs(2);

/// The writer's thread, stopped when dropped (waiting up to [`STOP_WAIT`] for it to end).
pub(crate) struct HookWriter {
    tx: mpsc::Sender<Msg>,
    thread: Mutex<Option<JoinHandle<()>>>,
    ended: Mutex<mpsc::Receiver<()>>,
}

impl HookWriter {
    pub(crate) fn spawn(view: RegistryView, parts: HookParts) -> Option<HookWriter> {
        let (tx, rx) = mpsc::channel();
        let (ended_tx, ended) = mpsc::channel();
        let thread = std::thread::Builder::new()
            .name("keitora-hooks".into())
            .spawn(move || {
                let _ended = Ended(ended_tx);
                let discover = || (parts.live)();
                let mut live = discover();
                let mut state = PassState::default();
                loop {
                    if state.wants_rediscover(Instant::now(), parts.gone_wait) {
                        live = discover();
                    }
                    run_pass(&view, &live, parts.gone_wait, &mut state, Instant::now());
                    match rx.recv_timeout(parts.period) {
                        Ok(Msg::Kick) | Err(RecvTimeoutError::Timeout) => {}
                        Ok(Msg::Stop) | Err(RecvTimeoutError::Disconnected) => break,
                    }
                    // Coalesce a burst of kicks into one pass.
                    while let Ok(m) = rx.try_recv() {
                        if matches!(m, Msg::Stop) {
                            return;
                        }
                    }
                }
            })
            .ok()?;
        Some(HookWriter {
            tx,
            thread: Mutex::new(Some(thread)),
            ended: Mutex::new(ended),
        })
    }

    /// A handle that asks for passes from another thread.
    pub(crate) fn kicker(&self) -> Kicker {
        Kicker(self.tx.clone())
    }
}

/// Asks the writer for a pass; a no-op once it has stopped.
#[derive(Clone)]
pub(crate) struct Kicker(mpsc::Sender<Msg>);

impl Kicker {
    pub(crate) fn kick(&self) {
        let _ = self.0.send(Msg::Kick);
    }
}

/// Tells the dropping side the thread has ended, however it ends.
struct Ended(mpsc::Sender<()>);

impl Drop for Ended {
    fn drop(&mut self) {
        let _ = self.0.send(());
    }
}

impl Drop for HookWriter {
    fn drop(&mut self) {
        let _ = self.tx.send(Msg::Stop);
        let thread = self.thread.lock().ok().and_then(|mut t| t.take());
        // Joined once it has ended; a pass still running past the wait finishes alone
        // (it only fills files that exist, so it creates nothing after us).
        let ended = self
            .ended
            .lock()
            .is_ok_and(|e| e.recv_timeout(STOP_WAIT).is_ok());
        if ended {
            if let Some(t) = thread {
                let _ = t.join();
            }
        }
    }
}

#[cfg(test)]
mod tests {
    /// The agent-integration knob turns the global Antigravity targets off; the host's
    /// Antigravity config folder, as the settings name it, moves the hooks file.
    #[test]
    fn agent_integration_is_off_when_the_knob_is_set() {
        use super::*;
        let home = PathBuf::from("u");
        let host = |off: bool, cfg: Option<PathBuf>| HostEnv {
            user_home: Some(home.clone()),
            antigravity_config: cfg,
            no_agent_integration: off,
            ..HostEnv::for_tests()
        };
        assert_eq!(LivePaths::from_host(&host(true, None)).agy, None);
        let on = LivePaths::from_host(&host(false, None))
            .agy
            .expect("on unless the knob is set");
        assert!(on.hooks_file.starts_with(&home), "{on:?}");
        assert!(on.trust_file.starts_with(&home), "{on:?}");
        let cfg = PathBuf::from("agy-config");
        let moved = LivePaths::from_host(&host(false, Some(cfg.clone())))
            .agy
            .unwrap();
        assert_eq!(moved.hooks_file, cfg.join("hooks.json"));
        // No user home: no global files at all.
        assert_eq!(LivePaths::from_host(&HostEnv::for_tests()).agy, None);
    }

    use super::*;
    use keitora_surfaces::contract::World as Spec;
    use keitora_tasks::CliKind;
    use keitora_test_home::TestHome;

    /// The standard Test home, its active project's worktrees (with their agent), and a
    /// runnable `keitora` inside it.
    struct World {
        _tmp: tempfile::TempDir,
        sb: TestHome,
        wts: Vec<(PathBuf, CliKind)>,
        bin: PathBuf,
    }

    /// `cli_path` is the registry's `[cli].path`; `{bin}` stands for the home's own.
    fn world(cli_path: Option<&str>) -> World {
        let tmp = tempfile::tempdir().unwrap();
        let sb = TestHome::create(&tmp.path().join("sb"), &Spec::standard()).unwrap();
        let bin = sb
            .bin()
            .join(format!("keitora{}", std::env::consts::EXE_SUFFIX));
        std::fs::create_dir_all(sb.bin()).unwrap();
        keitora_core::hooks::claude::write_executable(&bin, "#!/bin/sh\n");
        let mut user = UserConfig::load_from(&sb.registry()).unwrap();
        user.cli.path = cli_path.map(|p| p.replace("{bin}", &bin.to_string_lossy()));
        // One worktree of each agent that writes project files.
        let key = user.active.clone().unwrap();
        if let Some(entries) = user.projects.get_mut(&key).unwrap().worktrees.as_mut() {
            for (n, entry) in entries.iter_mut().enumerate() {
                entry.cli = Some(if n == 0 {
                    CliKind::Claude
                } else {
                    CliKind::Codex
                });
            }
        }
        #[allow(clippy::disallowed_methods)] // a Test home's own registry
        user.save_to(&sb.registry()).unwrap();
        let view = RegistryView::at(sb.registry());
        let pc = view.project_config(&key).unwrap();
        let wts = Config::from_project(pc)
            .resolved_worktrees_with(&user)
            .unwrap()
            .into_iter()
            .filter(|w| w.path.is_dir())
            .map(|w| (w.path, w.cli))
            .collect::<Vec<_>>();
        assert!(wts.len() >= 2, "the standard world has worktrees: {wts:?}");
        World {
            _tmp: tmp,
            sb,
            wts,
            bin,
        }
    }

    fn view(w: &World) -> RegistryView {
        RegistryView::at(w.sb.registry())
    }

    fn pass(w: &World, live: &LivePaths, state: &mut PassState, now: Instant) -> PassOutcome {
        run_pass(&view(w), live, Duration::from_secs(60), state, now)
    }

    fn claude_file(wt: &Path) -> PathBuf {
        wt.join(".claude").join("settings.local.json")
    }

    fn no_claude_files(w: &World) -> bool {
        w.wts.iter().all(|(wt, _)| !claude_file(wt).exists())
    }

    #[test]
    fn hooks_are_written_into_every_worktree_of_the_shown_project() {
        let w = world(Some("{bin}"));
        let mut state = PassState::default();
        let out = pass(&w, &LivePaths::default(), &mut state, Instant::now());
        assert_eq!(out.filled, w.wts.len());
        let bin =
            keitora_tasks::strip_extended_prefix_str(&w.bin.to_string_lossy()).replace('\\', "/");
        for (wt, cli) in &w.wts {
            let text = std::fs::read_to_string(claude_file(wt)).unwrap();
            assert!(text.contains(&bin), "{text}");
            let codex = wt.join(".codex").join("hooks.json");
            assert_eq!(codex.is_file(), *cli == CliKind::Codex, "{}", wt.display());
        }
        // Another project's worktrees are left alone.
        let other = worktrees_of(&w, "shared-tools");
        assert!(
            other.iter().all(|wt| !claude_file(wt).exists()),
            "{other:?}"
        );
        let again = pass(&w, &LivePaths::default(), &mut state, Instant::now());
        assert!(again.skipped, "nothing changed: no worktree file is read");
    }

    #[test]
    fn real_projects_use_the_live_binaries() {
        let w = world(None);
        let live = LivePaths {
            app_cli: Some(w.bin.to_string_lossy().into_owned()),
            on_path: None,
            agy: None,
        };
        let view = RegistryView::at(w.sb.registry());
        let out = run_pass(
            &view,
            &live,
            Duration::from_secs(60),
            &mut PassState::default(),
            Instant::now(),
        );
        assert_eq!(out.filled, w.wts.len());
        assert!(claude_file(&w.wts[0].0).is_file());
    }

    #[test]
    fn a_gone_binary_is_replaced_only_after_the_wait() {
        let w = world(Some("{bin}"));
        let wt = &w.wts[0].0;
        let gone =
            w.sb.root()
                .join("old")
                .join("keitora")
                .to_string_lossy()
                .replace('\\', "/");
        keitora_core::hooks::claude::install_hooks_for(wt, &gone);
        let before = std::fs::read_to_string(claude_file(wt)).unwrap();
        let mut state = PassState::default();
        let t0 = Instant::now();
        pass(&w, &LivePaths::default(), &mut state, t0);
        assert_eq!(
            std::fs::read_to_string(claude_file(wt)).unwrap(),
            before,
            "seen gone, left"
        );
        pass(
            &w,
            &LivePaths::default(),
            &mut state,
            t0 + Duration::from_secs(30),
        );
        assert_eq!(
            std::fs::read_to_string(claude_file(wt)).unwrap(),
            before,
            "still waiting"
        );
        pass(
            &w,
            &LivePaths::default(),
            &mut state,
            t0 + Duration::from_secs(61),
        );
        let after = std::fs::read_to_string(claude_file(wt)).unwrap();
        assert!(!after.contains(&gone), "replaced after the wait");
    }

    fn app_cli(bin: &str) -> LivePaths {
        LivePaths {
            app_cli: Some(bin.to_string()),
            ..LivePaths::default()
        }
    }

    /// Every worktree's hook files, by their text.
    fn hook_files(w: &World) -> Vec<String> {
        w.wts
            .iter()
            .flat_map(|(wt, _)| [claude_file(wt), wt.join(".codex").join("hooks.json")])
            .filter_map(|f| std::fs::read_to_string(f).ok())
            .collect()
    }

    #[test]
    fn an_app_updated_in_place_keeps_every_hook_as_it_is() {
        let w = world(None);
        let bin = bin_at(&w, "app");
        let live = app_cli(&bin);
        let mut state = PassState::default();
        let t0 = Instant::now();
        pass(&w, &live, &mut state, t0);
        let before = hook_files(&w);
        assert!(!before.is_empty());
        std::fs::remove_file(&bin).unwrap();
        keitora_core::hooks::claude::write_executable(Path::new(&bin), "#!/bin/sh\nexit 0\n");
        for secs in [1, 61, 122] {
            let out = pass(&w, &live, &mut state, t0 + Duration::from_secs(secs));
            assert_eq!(out.filled, 0, "{secs}");
        }
        assert_eq!(hook_files(&w), before);
    }

    #[test]
    fn a_moved_app_s_hooks_name_the_new_place_after_the_wait() {
        let w = world(None);
        let (old, new) = (bin_at(&w, "old-app"), bin_at(&w, "new-app"));
        let mut state = PassState::default();
        let t0 = Instant::now();
        pass(&w, &app_cli(&old), &mut state, t0);
        let named = |bin: &str| {
            let bin = bin.replace('\\', "/");
            let files = hook_files(&w);
            (
                files.iter().filter(|f| f.contains(&bin)).count(),
                files.len(),
            )
        };
        let (n, all) = named(&old);
        assert!(n == all && n > 0, "{n} of {all}");
        std::fs::remove_file(&old).unwrap();
        for secs in [1, 30] {
            pass(
                &w,
                &app_cli(&new),
                &mut state,
                t0 + Duration::from_secs(secs),
            );
            assert_eq!(named(&old), (all, all), "{secs}: still waiting");
        }
        pass(&w, &app_cli(&new), &mut state, t0 + Duration::from_secs(62));
        assert_eq!(named(&new), (all, all));
        assert_eq!(named(&old), (0, all));
    }

    #[test]
    fn a_folder_that_appears_later_is_filled() {
        let w = world(Some("{bin}"));
        let wt = w.wts[1].0.clone();
        std::fs::remove_dir_all(&wt).unwrap();
        let mut state = PassState::default();
        let none = LivePaths::default();
        pass(&w, &none, &mut state, Instant::now());
        assert!(!wt.exists(), "a missing folder is never created");
        std::fs::create_dir_all(&wt).unwrap();
        let out = pass(&w, &none, &mut state, Instant::now());
        assert!(!out.skipped, "the new folder changes the fingerprint");
        assert!(claude_file(&wt).is_file());
        // A deleted hook file is put back too.
        std::fs::remove_file(claude_file(&wt)).unwrap();
        pass(&w, &none, &mut state, Instant::now());
        assert!(claude_file(&wt).is_file());
    }

    #[test]
    fn every_tenth_pass_runs_in_full() {
        let w = world(Some("{bin}"));
        let mut state = PassState::default();
        let none = LivePaths::default();
        let skipped: Vec<bool> = (0..FULL_PASS_EVERY + 1)
            .map(|_| pass(&w, &none, &mut state, Instant::now()).skipped)
            .collect();
        assert!(!skipped[0]);
        assert!(skipped[1..FULL_PASS_EVERY as usize].iter().all(|s| *s));
        assert!(!skipped[FULL_PASS_EVERY as usize], "{skipped:?}");
    }

    #[test]
    fn the_gone_clock_restarts_on_another_project() {
        let mut state = PassState {
            last: Some(Fingerprint {
                key: "other-proj".into(),
                targets: Vec::new(),
                sources: KeitoraBinSources::default(),
            }),
            gone_since: Some(Instant::now() - Duration::from_secs(600)),
            ..PassState::default()
        };
        let w = world(Some("{bin}"));
        let wt = &w.wts[0].0;
        let gone =
            w.sb.root()
                .join("old")
                .join("keitora")
                .to_string_lossy()
                .replace('\\', "/");
        keitora_core::hooks::claude::install_hooks_for(wt, &gone);
        let before = std::fs::read_to_string(claude_file(wt)).unwrap();
        pass(&w, &LivePaths::default(), &mut state, Instant::now());
        assert_eq!(
            std::fs::read_to_string(claude_file(wt)).unwrap(),
            before,
            "another project's clock is no reason to replace this one's now"
        );
        assert!(
            state
                .gone_since
                .is_some_and(|t| t.elapsed() < Duration::from_secs(60)),
            "a fresh clock"
        );
    }

    #[test]
    fn the_writer_thread_stops_when_dropped() {
        let w = world(Some("{bin}"));
        let parts = HookParts {
            period: Duration::from_secs(3600),
            gone_wait: Duration::from_secs(60),
            live: Arc::new(LivePaths::default),
        };
        let writer = HookWriter::spawn(view(&w), parts).expect("a writer starts");
        writer.kicker().kick();
        drop(writer); // joins: the test hangs if the thread doesn't stop
    }

    /// The worktrees of `key` in `w` whose folders exist.
    fn worktrees_of(w: &World, key: &str) -> Vec<PathBuf> {
        let v = view(w);
        let user = v.load().unwrap();
        Config::from_project(v.project_config(key).unwrap())
            .resolved_worktrees_with(&user)
            .unwrap()
            .into_iter()
            .filter(|w| w.path.is_dir())
            .map(|w| w.path)
            .collect()
    }

    /// A runnable `keitora` at `<home>\<name>\keitora`, as a string a hook names.
    fn bin_at(w: &World, name: &str) -> String {
        let dir = w.sb.root().join(name);
        std::fs::create_dir_all(&dir).unwrap();
        let bin = dir.join(format!("keitora{}", std::env::consts::EXE_SUFFIX));
        keitora_core::hooks::claude::write_executable(&bin, "#!/bin/sh\n");
        bin.to_string_lossy().into_owned()
    }

    fn on_path(bin: &str) -> LivePaths {
        LivePaths {
            on_path: Some(bin.to_string()),
            ..LivePaths::default()
        }
    }

    /// A launch's fill of `dir` (a worktree of `shared-tools`, running `cli`) on `w`'s live
    /// registry, which it reads itself.
    fn fill(w: &World, live: &LivePaths, dir: &Path, cli: CliKind) -> Result<(), String> {
        let view = RegistryView::at(w.sb.registry());
        let launch = LaunchFill {
            key: "shared-tools",
            dir,
            cli,
            read: None,
        };
        fill_for_launch(&view, live, launch)
    }

    /// A launch's fill on real projects writes only its own worktree, in a project that is
    /// not the shown one, with the live binary; the shown project and the other worktrees
    /// are untouched. Codex gets its own file too.
    #[test]
    fn a_launch_fills_its_own_worktree_in_any_project() {
        let w = world(None);
        let live = on_path(&bin_at(&w, "live"));
        let other = worktrees_of(&w, "shared-tools");
        assert!(other.len() >= 2, "{other:?}");
        let (dir, rest) = other.split_first().unwrap();
        fill(&w, &live, dir, CliKind::Claude).unwrap();
        let text = std::fs::read_to_string(claude_file(dir)).unwrap();
        assert!(text.contains("keitora"), "{text}");
        assert!(!dir.join(".codex").exists(), "Claude has no Codex file");
        assert!(rest.iter().all(|wt| !claude_file(wt).exists()), "{rest:?}");
        assert!(no_claude_files(&w), "the shown project is untouched");
        fill(&w, &live, &rest[0], CliKind::Codex).unwrap();
        assert!(claude_file(&rest[0]).is_file());
        assert!(rest[0].join(".codex").join("hooks.json").is_file());
    }

    /// Gaps only: an existing live entry is never rewritten, even when another binary is
    /// live now.
    #[test]
    fn a_launch_never_rewrites_a_live_entry() {
        let w = world(None);
        let dir = &worktrees_of(&w, "shared-tools")[0];
        let first = on_path(&bin_at(&w, "first"));
        fill(&w, &first, dir, CliKind::Claude).unwrap();
        let before = std::fs::read(claude_file(dir)).unwrap();
        let second = on_path(&bin_at(&w, "second"));
        fill(&w, &second, dir, CliKind::Claude).unwrap();
        assert_eq!(std::fs::read(claude_file(dir)).unwrap(), before);
        let text = String::from_utf8(before).unwrap();
        assert!(text.contains("first") && !text.contains("second"), "{text}");
    }

    /// Entries naming a `keitora` that is gone run no hook: a launch replaces them with the
    /// live binary at once, as the writer's pass does once they have stayed gone.
    #[test]
    fn a_launch_replaces_entries_naming_a_gone_keitora() {
        let w = world(None);
        let dir = &worktrees_of(&w, "shared-tools")[0];
        let old = bin_at(&w, "old");
        fill(&w, &on_path(&old), dir, CliKind::Codex).unwrap();
        std::fs::remove_dir_all(Path::new(&old).parent().unwrap()).unwrap();
        let live = bin_at(&w, "live");
        fill(&w, &on_path(&live), dir, CliKind::Codex).unwrap();
        for file in [claude_file(dir), dir.join(".codex").join("hooks.json")] {
            // Compared with every separator as `/`, however the file spells it.
            let slashes = |t: &str| t.replace(r"\\", "/").replace('\\', "/");
            let text = slashes(&std::fs::read_to_string(&file).unwrap());
            assert!(text.contains(&slashes(&live)), "{}: {text}", file.display());
            assert!(!text.contains(&slashes(&old)), "{}: {text}", file.display());
        }
    }

    /// A launch that already read its project's registry entry hands it over: the fill
    /// reads no registry of its own.
    #[test]
    fn a_launch_s_own_read_is_used_without_another() {
        let w = world(None);
        let live = on_path(&bin_at(&w, "live"));
        let view = RegistryView::at(w.sb.registry());
        let read = (
            view.load().unwrap(),
            view.project_config("shared-tools").unwrap(),
        );
        let dir = &worktrees_of(&w, "shared-tools")[0];
        let before = view.reads();
        let launch = LaunchFill {
            key: "shared-tools",
            dir,
            cli: CliKind::Claude,
            read: Some(&read),
        };
        fill_for_launch(&view, &live, launch).unwrap();
        assert_eq!(view.reads(), before, "no registry read");
        assert!(claude_file(dir).is_file());
    }

    /// Every way a launch's hooks would be missing is refused with its reason, and writes
    /// nothing: no `keitora`, a hook file that can't be parsed.
    #[test]
    fn a_launch_whose_hooks_would_be_missing_is_refused() {
        let w = world(None);
        let live = on_path(&bin_at(&w, "live"));
        let dir = &worktrees_of(&w, "shared-tools")[0];
        let fill = |live: &LivePaths, cli| fill(&w, live, dir, cli);
        assert_eq!(
            fill(&LivePaths::default(), CliKind::Claude),
            Err(FILL_NO_BIN.into())
        );
        assert!(!claude_file(dir).exists());
        std::fs::create_dir_all(dir.join(".claude")).unwrap();
        std::fs::write(claude_file(dir), "{not json").unwrap();
        let why = fill(&live, CliKind::Claude).unwrap_err();
        assert!(
            why.contains("settings.local.json could not be read"),
            "{why}"
        );
        assert_eq!(
            std::fs::read_to_string(claude_file(dir)).unwrap(),
            "{not json"
        );
    }

    /// `live` with the global Antigravity files under `<home>\gemini` (never the user's).
    fn with_agy(w: &World, live: LivePaths) -> (LivePaths, AgyTargets) {
        let base = w.sb.root().join("gemini");
        let agy = AgyTargets {
            hooks_file: base.join("config").join("hooks.json"),
            trust_file: base.join("antigravity-cli").join("settings.json"),
        };
        let live = LivePaths {
            agy: Some(agy.clone()),
            ..live
        };
        (live, agy)
    }

    /// An Antigravity launch fills the global Antigravity files: Keitora's hook key naming the live `keitora`, and the worktree in the trusted
    /// workspaces. No worktree file is written. A Claude or Codex launch never touches the
    /// global files, even when they are named.
    #[test]
    fn an_antigravity_launch_fills_the_global_hook_and_the_worktree_s_trust() {
        let w = world(None);
        let bin = bin_at(&w, "live");
        let (live, agy) = with_agy(&w, on_path(&bin));
        let wts = worktrees_of(&w, "shared-tools");
        let (dir, rest) = wts.split_first().unwrap();
        fill(&w, &live, &rest[0], CliKind::Claude).unwrap();
        fill(&w, &live, &rest[0], CliKind::Codex).unwrap();
        assert!(!agy.hooks_file.exists() && !agy.trust_file.exists());
        fill(&w, &live, dir, CliKind::Antigravity).unwrap();
        let hooks: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(&agy.hooks_file).unwrap()).unwrap();
        let stop = hooks[keitora_core::hooks::antigravity::HOOK_NAME]["Stop"][0]["command"]
            .as_str()
            .unwrap()
            .replace('\\', "/");
        assert!(stop.contains(&bin.replace('\\', "/")), "{stop}");
        let trust: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(&agy.trust_file).unwrap()).unwrap();
        assert_eq!(
            trust["trustedWorkspaces"],
            serde_json::json!([dir.to_string_lossy()]),
            "{trust}"
        );
        assert!(
            !claude_file(dir).exists(),
            "no worktree file for Antigravity"
        );
        // Again: both files already right, nothing rewritten.
        let before = (
            std::fs::read(&agy.hooks_file).unwrap(),
            std::fs::read(&agy.trust_file).unwrap(),
        );
        fill(&w, &live, dir, CliKind::Antigravity).unwrap();
        let after = (
            std::fs::read(&agy.hooks_file).unwrap(),
            std::fs::read(&agy.trust_file).unwrap(),
        );
        assert_eq!(after, before);
    }

    /// An Antigravity launch whose global hooks file can't be read is refused with the
    /// file's name, the file left as it was. A trust file it can't read is left alone too,
    /// and doesn't hold the agent back: its hooks are in place.
    /// With no global files named (opted out) nothing global is written and the launch goes
    /// ahead, as there.
    #[test]
    fn an_antigravity_launch_refuses_a_hooks_file_it_cannot_fill() {
        let w = world(None);
        let (live, agy) = with_agy(&w, on_path(&bin_at(&w, "live")));
        let dir = &worktrees_of(&w, "shared-tools")[0];
        assert!(!agy.hooks_file.exists() && !agy.trust_file.exists());
        std::fs::create_dir_all(agy.hooks_file.parent().unwrap()).unwrap();
        std::fs::write(&agy.hooks_file, "{not json").unwrap();
        let why = fill(&w, &live, dir, CliKind::Antigravity).unwrap_err();
        assert!(why.contains(&agy.hooks_file.display().to_string()), "{why}");
        assert_eq!(
            std::fs::read_to_string(&agy.hooks_file).unwrap(),
            "{not json"
        );
        std::fs::remove_file(&agy.hooks_file).unwrap();
        std::fs::create_dir_all(agy.trust_file.parent().unwrap()).unwrap();
        std::fs::write(&agy.trust_file, "{not json").unwrap();
        fill(&w, &live, dir, CliKind::Antigravity).unwrap();
        assert!(agy.hooks_file.is_file());
        assert_eq!(
            std::fs::read_to_string(&agy.trust_file).unwrap(),
            "{not json"
        );
        std::fs::remove_file(&agy.hooks_file).unwrap();
        std::fs::remove_file(&agy.trust_file).unwrap();
        let opted_out = on_path(&bin_at(&w, "live"));
        fill(&w, &opted_out, dir, CliKind::Antigravity).unwrap();
        assert!(!agy.hooks_file.exists() && !agy.trust_file.exists());
    }

    /// Every hook command in `file`.
    fn commands(file: &Path) -> Vec<String> {
        let v: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(file).unwrap()).unwrap();
        let mut out = Vec::new();
        for entries in v["hooks"].as_object().into_iter().flat_map(|m| m.values()) {
            for e in entries.as_array().into_iter().flatten() {
                for h in e["hooks"].as_array().into_iter().flatten() {
                    out.extend(h["command"].as_str().map(str::to_string));
                }
            }
        }
        out
    }

    #[test]
    fn a_rewrite_points_every_worktree_s_keitora_entries_at_the_app_s_binary() {
        let w = world(None);
        let gone = w.sb.root().join("old-app").join("keitora-cli.exe");
        let gone = gone.to_string_lossy().into_owned();
        // Hooks name the binary with forward slashes on Windows.
        let named = |p: &str| p.replace('\\', "/");
        // Another Keitora's hooks, naming its own binary, beside the user's own entry.
        for (wt, cli) in &w.wts {
            let file = claude_file(wt);
            std::fs::create_dir_all(file.parent().unwrap()).unwrap();
            std::fs::write(
                &file,
                r#"{"theme":"mine","hooks":{"Stop":[{"hooks":[{"type":"command","command":"my-own-hook"}]}]}}"#,
            )
            .unwrap();
            keitora_core::hooks::claude::install_hooks_for(wt, &gone);
            if *cli == CliKind::Codex {
                keitora_core::hooks::codex::install_codex_hooks_for(wt, &gone);
            }
            assert!(commands(&file).iter().any(|c| c.contains(&named(&gone))));
        }
        let agy = w.sb.root().join("gemini").join("hooks.json");
        std::fs::create_dir_all(agy.parent().unwrap()).unwrap();
        keitora_core::hooks::antigravity::apply_hooks_at(&agy, cfg!(windows), Some(&gone), true)
            .unwrap();
        // One worktree folder gone: skipped, never created again.
        let (missing, _) = w.wts.last().unwrap().clone();
        std::fs::remove_dir_all(&missing).unwrap();
        let app = w.bin.to_string_lossy().into_owned();
        let live = LivePaths {
            app_cli: Some(app.clone()),
            on_path: None,
            agy: Some(AgyTargets {
                hooks_file: agy.clone(),
                trust_file: w.sb.root().join("gemini").join("trust.json"),
            }),
        };
        let got = rewrite_with(&view(&w), &live).unwrap();
        assert!(got.failed.is_empty(), "{got:?}");
        assert!(
            got.missing >= 1,
            "the removed worktree among the missing: {got:?}"
        );
        assert!(!missing.exists(), "a missing worktree is never created");
        assert_eq!(got.agy, Some(true));
        for (wt, cli) in w.wts.iter().filter(|(p, _)| p.is_dir()) {
            let file = claude_file(wt);
            let cmds = commands(&file);
            assert!(cmds.iter().all(|c| !c.contains(&named(&gone))), "{cmds:?}");
            assert!(cmds.iter().any(|c| c.contains(&named(&app))), "{cmds:?}");
            assert!(
                cmds.iter().any(|c| c == "my-own-hook"),
                "the user's entry stays"
            );
            let v: serde_json::Value =
                serde_json::from_str(&std::fs::read_to_string(&file).unwrap()).unwrap();
            assert_eq!(v["theme"], "mine", "other keys stay");
            if *cli == CliKind::Codex {
                let codex = commands(&wt.join(".codex").join("hooks.json"));
                assert!(
                    codex.iter().all(|c| !c.contains(&named(&gone))),
                    "{codex:?}"
                );
            }
        }
        let agy_text = std::fs::read_to_string(&agy).unwrap();
        assert!(!agy_text.contains("old-app"), "{agy_text}");
        // Idempotent: a second rewrite writes nothing.
        let again = rewrite_with(&view(&w), &live).unwrap();
        assert_eq!((again.written, again.agy), (0, Some(false)), "{again:?}");
    }

    #[test]
    fn a_mac_s_hooks_name_the_shipped_keitora_over_another_on_path() {
        let ours = Path::new("/app/keitora-cli");
        let other = || Some(PathBuf::from("/other/keitora"));
        let pick = |mac, shipped, on_path| ours_on_path(mac, shipped, on_path);
        assert_eq!(pick(true, Some(ours), other()), Some(ours.into()));
        assert_eq!(
            pick(true, Some(ours), None),
            None,
            "the override stays first"
        );
        assert_eq!(pick(true, None, other()), other(), "it ships none");
        assert_eq!(pick(false, Some(ours), other()), other());
    }

    /// The written hook itself, run by a shell whose `PATH` starts with another `keitora`.
    #[cfg(unix)]
    #[test]
    fn a_hook_runs_our_keitora_when_another_is_first_on_the_shell_s_path() {
        let w = world(None);
        let dir = w.sb.root().join("two keitoras");
        let program = |name: &str| {
            let bin = dir.join(name).join("keitora");
            std::fs::create_dir_all(bin.parent().unwrap()).unwrap();
            let ran = dir.join(format!("{name}.ran"));
            keitora_core::hooks::claude::write_executable(
                &bin,
                &format!("#!/bin/sh\necho ran >> '{}'\n", ran.display()),
            );
            (bin, ran)
        };
        let ((ours, our_run), (other, other_run)) = (program("ours"), program("other"));
        let on_path = ours_on_path(true, Some(&ours), Some(other.clone()));
        let text = |p: &Path| p.to_string_lossy().into_owned();
        let live = LivePaths {
            app_cli: Some(text(&ours)),
            on_path: on_path.as_deref().map(text),
            agy: None,
        };
        let wt = &w.wts[0].0;
        fill(&w, &live, wt, CliKind::Claude).unwrap();
        let cmds = commands(&claude_file(wt));
        assert!(!cmds.is_empty());
        for c in &cmds {
            let ok = std::process::Command::new("/bin/sh")
                .args(["-c", c])
                .env_clear()
                .env(
                    "PATH",
                    format!("{}:/usr/bin:/bin", other.parent().unwrap().display()),
                )
                .stdin(std::process::Stdio::null())
                .status()
                .unwrap();
            assert!(ok.success(), "{c}");
        }
        assert!(our_run.is_file());
        assert!(!other_run.exists());
    }
}
