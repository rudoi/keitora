//! The rail's controller: the one place a rail intent becomes a Surface call. It holds
//! no state and raises no toast; `RailStore::begin` decides whether an intent runs and
//! `RailStore::settle` folds its result (`store/intents.rs`). The view only dispatches
//! intents and shows what the fold returns.

use futures::future::BoxFuture;
use futures::{FutureExt, TryFutureExt};
use keitora_surfaces::drive::DriveAction;
use keitora_surfaces::transfer::{TransferMode, TransferPreview};
use keitora_surfaces::{BackendError, BackendFuture, CliKind, DepsStatus, EventReceiver, Keitora};

use crate::dialog::copy::SessionKill;
use crate::rail::drive_badge::DriveMenuItem;
use crate::rail::OpenTarget;
use crate::store::{load_all, Read, Update};

/// Something the rail asks the backend to do.
#[derive(Clone, Debug, PartialEq)]
pub enum RailIntent {
    /// Make `key` the active project; a quiet switch raises no toast when it succeeds.
    SwitchProject { key: String, quiet: bool },
    /// Save a dropped order. `waited` marks the save that waited for an earlier one to
    /// settle: the store's queue already counts it as running.
    SaveOrder { order: Vec<String>, waited: bool },
    /// Restart, start fresh or terminate a session.
    SessionRun {
        kind: SessionKill,
        resolved: String,
        worktree: String,
    },
    /// Launch a stopped session.
    Launch {
        resolved: String,
        worktree: String,
        fresh: bool,
    },
    /// Recovery starts a session fresh (after its confirm).
    StartFresh { resolved: String, worktree: String },
    /// Recovery resumes a suspended session ahead of its queue.
    RecoveryFocus { resolved: String, worktree: String },
    /// A drive menu entry on `driven`, driven by `driver`.
    Drive {
        item: DriveMenuItem,
        resolved: String,
        driven: String,
        driver: String,
    },
    /// Read the Claude transcript a transfer to Codex would import, for its confirm.
    TransferPreview { resolved: String, worktree: String },
    /// A transfer or switch with no pane overlay store to run its phases; `jsonl` is the
    /// Claude transcript the user confirmed (`None`: the newest).
    TransferDirect {
        resolved: String,
        worktree: String,
        to: CliKind,
        mode: TransferMode,
        jsonl: Option<String>,
    },
    /// Remove a project from the registry (after its confirm).
    RemoveProject { key: String },
    /// Reveal a project's root in the file manager.
    RevealProject { key: String },
    /// Open a lane's folder or shell.
    OpenLane {
        key: String,
        name: String,
        target: OpenTarget,
    },
    /// Restart the daemon, or restart herdr onto its new binary (`finish`).
    RestartDaemon { finish: bool },
}

/// The typed result of an intent's call.
#[derive(Clone, Debug, PartialEq)]
pub enum Done {
    Unit(Result<(), BackendError>),
    Launched(Result<u64, BackendError>),
    /// A drive action: how many sessions it touched.
    Count(Result<u32, BackendError>),
    /// Start fresh: whether recovery took it.
    Fresh(Result<bool, BackendError>),
    /// Restart to finish: the deps status it left.
    Deps(Result<Box<DepsStatus>, BackendError>),
    /// A transfer preview: the transcript the import would read.
    Preview(Result<TransferPreview, BackendError>),
}

impl Done {
    /// The call's error, whatever it returned.
    pub fn error(&self) -> Option<&BackendError> {
        match self {
            Done::Unit(r) => r.as_ref().err(),
            Done::Launched(r) => r.as_ref().err(),
            Done::Count(r) => r.as_ref().err(),
            Done::Fresh(r) => r.as_ref().err(),
            Done::Deps(r) => r.as_ref().err(),
            Done::Preview(r) => r.as_ref().err(),
        }
    }
}

/// An intent and its result.
#[derive(Clone, Debug, PartialEq)]
pub struct Settled {
    pub intent: RailIntent,
    pub done: Done,
}

#[derive(Clone)]
pub struct RailController {
    keitora: Keitora,
}

fn unit(f: BackendFuture<()>) -> BoxFuture<'static, Done> {
    f.map(Done::Unit).boxed()
}

fn launched(f: BackendFuture<u64>) -> BoxFuture<'static, Done> {
    f.map(Done::Launched).boxed()
}

impl RailController {
    pub fn new(keitora: Keitora) -> Self {
        RailController { keitora }
    }

    /// The world's events.
    pub fn subscribe(&self) -> EventReceiver {
        self.keitora.subscribe()
    }

    /// Run reads concurrently (`load_all`).
    pub fn read(&self, reads: Vec<Read>) -> BoxFuture<'static, Vec<Update>> {
        let k = self.keitora.clone();
        async move { load_all(&k, reads).await }.boxed()
    }

    /// Run an intent's call.
    pub fn run(&self, intent: RailIntent) -> BoxFuture<'static, Settled> {
        let k = &self.keitora;
        let done: BoxFuture<'static, Done> = match &intent {
            RailIntent::SwitchProject { key, .. } => unit(k.projects.set_active_project(key)),
            RailIntent::SaveOrder { order, .. } => unit(k.projects.reorder_projects(order)),
            RailIntent::SessionRun {
                kind,
                resolved,
                worktree,
            } => match kind {
                SessionKill::Restart => {
                    launched(k.sessions.session_restart(resolved, worktree, false))
                }
                SessionKill::Fresh => {
                    launched(k.sessions.session_restart(resolved, worktree, true))
                }
                SessionKill::Terminate => unit(k.sessions.session_terminate(resolved, worktree)),
            },
            RailIntent::Launch {
                resolved,
                worktree,
                fresh,
            } => launched(k.sessions.session_launch(resolved, worktree, *fresh)),
            RailIntent::StartFresh { resolved, worktree } => k
                .sessions
                .recovery_start_fresh(resolved, worktree)
                .map(Done::Fresh)
                .boxed(),
            RailIntent::RecoveryFocus { resolved, worktree } => {
                unit(k.sessions.recovery_focus(resolved, worktree))
            }
            RailIntent::Drive {
                item,
                resolved,
                driven,
                ..
            } => {
                let action = match item {
                    DriveMenuItem::TakeOver => DriveAction::TakeOver,
                    DriveMenuItem::PauseDriver => DriveAction::Pause { paused: true },
                    DriveMenuItem::ResumeDriver => DriveAction::Pause { paused: false },
                    DriveMenuItem::Release => DriveAction::Release,
                };
                k.sessions
                    .drive(resolved, driven, action)
                    .map(Done::Count)
                    .boxed()
            }
            RailIntent::TransferPreview { resolved, worktree } => k
                .sessions
                .transfer_preview(resolved, worktree)
                .map(Done::Preview)
                .boxed(),
            RailIntent::TransferDirect {
                resolved,
                worktree,
                to,
                mode,
                jsonl,
            } => unit(
                crate::pane_overlay_store::start(
                    &*k.sessions,
                    resolved,
                    worktree,
                    *to,
                    *mode,
                    jsonl.clone(),
                )
                .map_ok(|_| ())
                .boxed(),
            ),
            RailIntent::RemoveProject { key } => unit(k.projects.remove_project(key)),
            RailIntent::RevealProject { key } => unit(k.projects.reveal_project_root(key)),
            RailIntent::OpenLane { key, name, target } => unit(match target {
                OpenTarget::Folder => k.projects.open_worktree_folder(key, name),
                OpenTarget::Shell => k.projects.open_worktree_shell(key, name),
            }),
            RailIntent::RestartDaemon { finish: true } => k
                .settings
                .deps_restart_to_finish()
                .map(|r| Done::Deps(r.map(Box::new)))
                .boxed(),
            RailIntent::RestartDaemon { finish: false } => unit(k.sessions.daemon_restart()),
        };
        async move {
            Settled {
                intent,
                done: done.await,
            }
        }
        .boxed()
    }
}

#[cfg(test)]
#[path = "rail_controller_tests.rs"]
mod tests;
