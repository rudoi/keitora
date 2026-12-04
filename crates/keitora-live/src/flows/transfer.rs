//! The transfer, switch and handoff on the real backend: the core flow
//! ([`keitora_core::transfer::flow`]) on a thread of its own per call, with the
//! [`FlowGuard`] as its vet, the backend's own transfer registry, and the backend's panes
//! and launcher.
//!
//! The flows run on the home's live lanes ([`super::guard::LiveFlows`]): the target CLI and
//! Codex are the ones the lane's own launcher vets (a transfer's pair is checked before
//! either), the registry is written only through the narrow write, and the Codex -> Claude
//! summary is typed only into the lane that transfer relaunched, once.
//!
//! The thread holds the backend only weakly: once the backend is dropped, an import in
//! flight is cancelled (`request_cancel_all`) and nothing is persisted after it.

use std::panic::{catch_unwind, AssertUnwindSafe};
use std::path::Path;
use std::sync::{Arc, Weak};

use futures::channel::oneshot;
use futures::future::{self, FutureExt};
use keitora_core::session::SessionKey;
use keitora_core::transfer::codex_env::CodexEnvProbe;
use keitora_core::transfer::flow::{self, Flow, FlowError, Req, Vet};
use keitora_core::transfer::registry::OwnedTransferGuard;
use keitora_core::transfer::steps::{self, InjectError};
use keitora_core::transfer::transcript::{build_preview, find_live_claude_jsonl};
use keitora_core::transfer::{
    changes_worktrees, check_transfer_pair, preview_source_check, source_cli, PaneControl,
    PaneError, TransferHome, TransferOutcome, VettedExe,
};
use keitora_core::EmitSink;
use keitora_surfaces::rules::TRANSFER_IN_PROGRESS;
use keitora_surfaces::transfer::{TransferOutcome as ModelOutcome, TransferPreview};
use keitora_surfaces::{BackendError, BackendFuture, Event};
use keitora_tasks::{CliKind, ProjectConfig, UserConfig};

use super::guard::LiveFlows;
use super::{FlowGuard, FlowSink, HoldGuard};
use crate::real::{launch_settings_of, map_one, resolve_unique, stopped, State};
use crate::sessions::pane_io::HandoffPanes;
use crate::sessions::LiveLane;

/// The longest handoff summary typed into a session.
pub const HANDOFF_MAX: usize = 8 * 1024;

/// What a transfer thread runs.
#[derive(Clone, Debug)]
pub(crate) enum Mode {
    /// Carry the conversation over to `to` (Claude -> Codex reads `jsonl` if given).
    Transfer { to: CliKind, jsonl: Option<String> },
    /// Start `to` fresh.
    Switch { to: CliKind },
}

impl Mode {
    fn verb(&self) -> &'static str {
        match self {
            Mode::Transfer { .. } => "transferring",
            Mode::Switch { .. } => "switching",
        }
    }
}

/// What one transfer or switch runs with, decided once after the flow gate: the target CLI
/// passed the lane's own launcher, and `codex` is the Codex a transfer runs (`None` for a
/// switch, which runs none), vetted once and held for the whole run.
pub(crate) struct FlowEnv {
    codex: Option<VettedExe>,
}

/// The guard as the core flow's vet, over the run's [`FlowEnv`]: the worktree and
/// transcript as [`FlowGuard::live_paths`] checks them, and no exe but the run's held Codex.
pub(crate) struct GuardVet<'a> {
    pub(crate) guard: &'a FlowGuard,
    pub(crate) env: &'a FlowEnv,
}

impl Vet for GuardVet<'_> {
    fn exe(&self, exe: &str) -> Result<VettedExe, String> {
        match &self.env.codex {
            Some(codex) if Path::new(exe) == codex.path() => Ok(codex.clone()),
            _ => Err(format!(
                "{exe} is not the Codex this live lane's launcher vetted"
            )),
        }
    }

    fn paths(&self, cwd: &Path, jsonl: Option<&Path>) -> Result<(), String> {
        self.guard
            .live_paths(cwd, jsonl)
            .map_err(|e| e.message().to_string())
    }
}

/// Run `mode` on `worktree` of the project resolved as `project` on a thread of its own;
/// the reply comes back when it ends. A thread that panics answers `Failed`. The project is
/// resolved, and the worktree held and marked in the transfer registry, before the thread
/// starts: a terminate or a second transfer right after this call is refused.
pub(crate) fn spawn(
    state: &Arc<State>,
    project: &str,
    worktree: &str,
    mode: Mode,
) -> BackendFuture<ModelOutcome> {
    let held = match take(state, project, worktree, &mode) {
        Ok(held) => held,
        Err(e) => return future::ready(Err(e)).boxed(),
    };
    let (tx, rx) = oneshot::channel();
    let weak = Arc::downgrade(state);
    let (project, worktree) = (project.to_string(), worktree.to_string());
    let spawned = std::thread::Builder::new()
        .name("keitora-real-transfer".into())
        .spawn(move || {
            let r = catch_unwind(AssertUnwindSafe(|| {
                run(&weak, &project, &worktree, mode, held)
            }))
            .unwrap_or_else(|_| Err(BackendError::Failed("the transfer thread panicked".into())));
            let _ = tx.send(r);
        });
    if let Err(e) = spawned {
        let e = BackendError::Failed(format!("couldn't start the transfer: {e}"));
        return future::ready(Err(e)).boxed();
    }
    rx.map(|r| {
        r.unwrap_or_else(|_| Err(BackendError::Failed("the transfer thread panicked".into())))
    })
    .boxed()
}

/// What a transfer takes before its thread starts: the registry it read, the project's
/// registry key and config, what it runs with, the registry marker and the worktree's hold.
struct Taken {
    user: UserConfig,
    config: ProjectConfig,
    env: FlowEnv,
    owned: OwnedTransferGuard,
    hold: HoldGuard,
}

/// The one registered project of `user` resolved as `project` (with its registry key),
/// over every project as a read resolves it: refused when none or two do. The transfer,
/// its readiness check and its preview all resolve through here, so they never disagree.
fn resolve(
    state: &State,
    user: &UserConfig,
    project: &str,
) -> Result<(String, ProjectConfig), BackendError> {
    resolve_unique(project, state.configs_by_key(user), |(_, c)| {
        c.project.name.as_str()
    })
}

/// Resolve `project` to exactly one registered project, as this home resolves projects
/// (refused, with nothing held, when none or two do), decide what `mode` runs with (as the
/// lane's own launcher vets it: [`live_env`]), then mark `worktree` in the transfer
/// registry and hold it. The flow gate already passed.
fn take(state: &State, project: &str, worktree: &str, mode: &Mode) -> Result<Taken, BackendError> {
    state.refuse_held()?;
    let user = state.load()?;
    let (reg_key, config) = resolve(state, &user, project)?;
    let env = live_env(state, reg_key, worktree, &user, &config, mode)?;
    let owned = state
        .transfers
        .begin_owned(project, worktree)
        .map_err(|_| BackendError::Failed(TRANSFER_IN_PROGRESS.into()))?;
    let key = SessionKey {
        project: project.to_string(),
        worktree: worktree.to_string(),
    };
    let hold = state.holds.hold(&key);
    Ok(Taken {
        user,
        config,
        env,
        owned,
        hold,
    })
}

/// Whether a transfer of `worktree` of the project resolved as `project`, a live lane, to
/// `to` could run now, checked as [`live_env`] checks it when it runs (the target passes the
/// lane's own launcher, and the Codex it runs the flow's vet): nothing is marked or held.
/// A drive swap asks this before the human confirms it.
pub(crate) fn live_ready(
    state: &State,
    project: &str,
    worktree: &str,
    to: CliKind,
) -> Result<(), BackendError> {
    let user = state.load()?;
    let (key, config) = resolve(state, &user, project)?;
    let mode = Mode::Transfer { to, jsonl: None };
    live_env(state, key, worktree, &user, &config, &mode).map(drop)
}

/// On the live lane `worktree` of the project registered as `key`, what `mode` runs with,
/// before anything runs: a transfer's pair must be one a transfer carries
/// ([`check_transfer_pair`]: Claude and Codex, so a transfer to or from Antigravity is
/// refused before any exe is vetted), the target CLI must pass the lane's own launcher, and
/// a transfer's Codex (the one it imports or summarizes with) is the launcher's, vetted and
/// held once ([`FlowGuard::vet_live_codex`]).
fn live_env(
    state: &State,
    key: String,
    worktree: &str,
    user: &UserConfig,
    config: &ProjectConfig,
    mode: &Mode,
) -> Result<FlowEnv, BackendError> {
    let lane = LiveLane {
        key,
        worktree: worktree.to_string(),
        dir: config.worktree_path(worktree),
    };
    let se = state.sessions().ok_or_else(|| {
        BackendError::Unavailable("live lanes need the app's own sessions".into())
    })?;
    let read = Some((user.clone(), config.clone()));
    let exe = |cli: CliKind| {
        let configured = launch_settings_of(read.as_ref(), cli).configured;
        se.launcher().exe_for(cli, &lane, configured.as_deref())
    };
    let codex = match mode {
        Mode::Switch { to } => {
            exe(*to)?;
            None
        }
        Mode::Transfer { to, .. } => {
            check_transfer_pair(source_cli(user, config, &lane.worktree), *to)
                .map_err(BackendError::Failed)?;
            let target = exe(*to)?;
            let codex = match to {
                CliKind::Codex => target,
                _ => exe(CliKind::Codex)?,
            };
            Some(state.guard.vet_live_codex(&codex)?)
        }
    };
    Ok(FlowEnv { codex })
}

/// The transfer thread's body.
fn run(
    weak: &Weak<State>,
    project: &str,
    worktree: &str,
    mode: Mode,
    taken: Taken,
) -> Result<ModelOutcome, BackendError> {
    let Taken {
        user,
        config,
        env,
        owned,
        hold,
    } = taken;
    let state = weak.upgrade().ok_or_else(stopped)?;
    let guard = Arc::clone(&state.guard);
    let registry = state.transfers.clone();
    let key = SessionKey {
        project: project.to_string(),
        worktree: worktree.to_string(),
    };
    let panes = Arc::clone(&state.panes);
    if panes.is_terminated(&key) {
        return Err(BackendError::Failed(format!(
            "session is terminated; launch it before {}",
            mode.verb()
        )));
    }
    let source = source_cli(&user, &config, worktree);
    if let Mode::Transfer { to, .. } = &mode {
        check_transfer_pair(source, *to).map_err(BackendError::Failed)?;
    }
    let home = match &env.codex {
        Some(codex) => guard.live_transfer_home(codex.path())?,
        // A switch runs no Codex.
        None => guard.live_quiet_home("switching agents")?,
    };
    let live = guard.require_flows("transferring a session")?;
    let launcher = Arc::clone(&state.launcher);
    let sink: Arc<dyn EmitSink> = Arc::new(FlowSink(weak.clone()));
    let discover_codex = || None;
    // Codex's home as the run's Codex resolves it: the lane's held Codex and the user's own
    // `CODEX_HOME`.
    let (configured, env_codex_home, home_dir) = (
        env.codex
            .as_ref()
            .map(|c| c.path().to_string_lossy().into_owned()),
        live.env_codex_home(),
        live.user_home().map(Path::to_path_buf),
    );
    let probe = CodexEnvProbe {
        configured,
        discover: &discover_codex,
        base_path: None,
        env_codex_home,
        home_dir,
        path_sep: ';',
    };
    // The target already passed its launcher's vet.
    let target_available = |_: CliKind| true;
    // From here the thread holds the backend only weakly.
    drop(state);
    let vet = GuardVet {
        guard: &guard,
        env: &env,
    };
    let alive = || weak.upgrade().is_some_and(|s| s.is_live());
    let f = Flow {
        home: &home,
        panes: &*panes,
        launcher: &*launcher,
        registry: &registry,
        sink,
        vet: &vet,
        probe: &probe,
        client_version: env!("CARGO_PKG_VERSION"),
        alive: &alive,
    };
    let (target, jsonl, switching) = match &mode {
        Mode::Transfer { to, jsonl } => (*to, jsonl.clone(), false),
        Mode::Switch { to } => (*to, None, true),
    };
    let r = Req {
        project,
        worktree,
        user: &user,
        config: &config,
        jsonl,
        target,
    };
    let result = match (&mode, target) {
        (Mode::Switch { .. }, _) => flow::switch(&f, &owned, &r, target_available(target)),
        (Mode::Transfer { .. }, CliKind::Codex) => flow::claude_to_codex(&f, &owned, &r),
        (Mode::Transfer { .. }, _) => flow::codex_to_claude(&f, &owned, &r),
    };
    // A live Codex -> Claude move may type its own summary into the lane it relaunches.
    if matches!(
        (&mode, &result),
        (Mode::Transfer { .. }, Ok(TransferOutcome::Done))
    ) {
        if let Some(state) = weak.upgrade() {
            state.admit_handoff(&SessionKey {
                project: project.to_string(),
                worktree: worktree.to_string(),
            });
        }
    }
    drop(hold);
    drop(owned);
    let result: Result<TransferOutcome, BackendError> = result.map_err(|e| match e {
        FlowError::Refused(m) => BackendError::Unavailable(m),
        FlowError::Failed(m) => BackendError::Failed(m),
    });
    let changed = changes_worktrees(&result.clone().map_err(|e| e.message().to_string()));
    if changed || switching {
        if let Some(state) = weak.upgrade() {
            state.send(Event::WorktreesChanged);
        }
    }
    map_outcome(&result?)
}

/// The live Claude transcript of `worktree` of the project resolved as `project`, as the
/// transfer confirm shows it before the import: the project resolved as [`spawn`] resolves
/// it, the worktree's own provider checked (only a Claude session has a transcript to
/// import), and the transcript found where the import looks for it (the live flows' Claude
/// projects folder, so the preview and the import never disagree). Reads only.
pub(crate) fn preview(
    state: &State,
    project: &str,
    worktree: &str,
) -> Result<TransferPreview, BackendError> {
    let user = state.load()?;
    let (_, config) = resolve(state, &user, project)?;
    if !config.worktrees().iter().any(|w| w == worktree) {
        return Err(BackendError::NotFound(format!("worktree {worktree}")));
    }
    preview_source_check(source_cli(&user, &config, worktree)).map_err(BackendError::Invalid)?;
    let projects = state
        .guard
        .live_flows()
        .and_then(LiveFlows::claude_projects)
        .ok_or_else(|| BackendError::Unavailable("Claude's projects folder is not known".into()))?;
    let path = find_live_claude_jsonl(projects, &config.worktree_path(worktree))
        .map_err(BackendError::Failed)?;
    let p = build_preview(&path).map_err(BackendError::Failed)?;
    Ok(TransferPreview {
        path: p.path,
        filename: p.filename,
        mtime: p.mtime,
        first_user_line: p.first_user_line,
    })
}

/// The home-scrubbed diagnostics text of `worktree`'s last transfer trail in the project
/// resolved as `project`: this backend's own transfer registry, the user's home (as the Run
/// settings name it) replaced with `~`, and this build's version in the header.
pub(crate) fn diagnostics(state: &State, project: &str, worktree: &str) -> Option<String> {
    let home = state
        .home()
        .tools()
        .user_home()
        .map(|h| h.to_string_lossy().into_owned());
    keitora_core::transfer::registry::diagnostics_text(
        &state.transfers,
        project,
        worktree,
        home.as_deref(),
        env!("CARGO_PKG_VERSION"),
    )
}

/// The core outcome as the rail's; one that doesn't map fails the call (its events may be
/// dropped, never its reply).
pub(crate) fn map_outcome(outcome: &TransferOutcome) -> Result<ModelOutcome, BackendError> {
    map_one(outcome).ok_or_else(|| BackendError::Failed("unreadable transfer outcome".into()))
}

/// Type the pending handoff summary of `key` into its session, once. `Ok(false)`: none
/// is pending. A summary over [`HANDOFF_MAX`] (`Invalid`), or a pane that refuses
/// (`Unavailable`), keeps the file. On a live lane only the summary of a Codex -> Claude
/// move this run made is pending, and it is typed only into that lane's Claude
/// ([`HandoffPanes`]): no other line is admitted this way.
pub(crate) fn inject(state: &State, key: &SessionKey) -> Result<bool, BackendError> {
    state.guard.require_flows("injecting the handoff summary")?;
    if !state.handoff_admitted(key) {
        return Ok(false);
    }
    let se = state.sessions().ok_or_else(|| {
        BackendError::Unavailable("live lanes need the app's own sessions".into())
    })?;
    let panes: Arc<dyn PaneControl> = Arc::new(HandoffPanes::new(Arc::clone(se), state.weak()));
    let home: TransferHome = state
        .guard
        .live_quiet_home("injecting the handoff summary")?;
    match steps::inject(&home, &*panes, key, Some(HANDOFF_MAX)) {
        Ok(typed) => {
            state.settle_handoff(key);
            Ok(typed)
        }
        // Permanent (a retry types nothing more): `Invalid`, never the retryable
        // `Unavailable` of a pane that isn't ready yet.
        Err(InjectError::TooLong) => Err(BackendError::Invalid(
            "the handoff summary is over 8 KiB".into(),
        )),
        Err(InjectError::Pane(PaneError::Refused(m))) => Err(BackendError::Unavailable(m)),
        Err(e) => Err(BackendError::Failed(e.to_string())),
    }
}
