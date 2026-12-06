//! The live Sessions Surface.

use std::sync::Arc;

use futures::future::{self, FutureExt};
use keitora_core::recovery::machine::Phase;
use keitora_core::session::SessionKey;
use keitora_surfaces::drive::DriveAction;
use keitora_surfaces::transfer::{TransferMode, TransferOutcome};
use keitora_surfaces::{
    rules, BackendError, BackendFuture, CliKind, DaemonInfo, DaemonRecovery, DaemonStats,
    DriveView, SessionHint, WorktreeActivity, WorktreeSession as ModelSession,
};

use crate::flows::drive as flow_drive;
use crate::flows::transfer::{self as flow_transfer, Mode};
use crate::real::{
    active_config, empty, map_rows, no_private_server, no_sessions, on_thread, Exec, PUBLISH_POLL,
    PUBLISH_WAIT,
};
use crate::sessions::recovery as rec;
impl keitora_surfaces::Sessions for Exec {
    fn sessions_list(&self) -> BackendFuture<Vec<ModelSession>> {
        self.job(|s| {
            let user = s.load()?;
            match active_config(&s.view, &user) {
                Some(config) => Ok(map_rows(s.session_rows(&user, &config)?)),
                None => Ok(Vec::new()),
            }
        })
    }

    /// Each worktree's branch, workflow stage, build and drive state. Nothing counts as
    /// busy: no herdr server confirms sessions on this backend yet.
    fn worktree_activity(&self) -> BackendFuture<Vec<WorktreeActivity>> {
        self.job(|s| Ok(map_rows(s.activity_now()?)))
    }

    /// The home's own server as last seen (read directly, never queued behind a session
    /// action). Without a host no server runs here: nothing to restart and no sessions to
    /// stop on quit.
    fn daemon_status(&self) -> BackendFuture<DaemonInfo> {
        let info = match &self.sessions {
            Some((se, _)) => se.daemon_info(),
            None => DaemonInfo::never_started(),
        };
        future::ready(Ok(info)).boxed()
    }

    fn daemon_stats(&self) -> BackendFuture<DaemonStats> {
        let stats = match &self.sessions {
            Some((se, _)) => se.daemon_stats(),
            None => DaemonStats::stopped(),
        };
        future::ready(Ok(stats)).boxed()
    }

    /// The recovery snapshot last emitted (read directly, never queued behind a session
    /// action); healthy before the first, and without a server.
    fn daemon_recovery(&self) -> BackendFuture<DaemonRecovery> {
        let snap = match &self.sessions {
            Some((se, _)) => se.daemon_recovery(),
            None => DaemonRecovery::healthy(),
        };
        future::ready(Ok(snap)).boxed()
    }

    /// The sessions running on the home's server; none without one. Read directly, never
    /// queued behind a session action.
    fn daemon_list_sessions(&self) -> BackendFuture<Vec<SessionHint>> {
        match &self.sessions {
            Some((se, _)) => future::ready(Ok(se.hints())).boxed(),
            None => empty(),
        }
    }

    /// Runs the home's agent, in the worktree's conversation or, with `fresh`, a new one.
    /// Admitted while recovery is healthy or resuming (refused if a resume holds the lane);
    /// refused while it restarts the server, waits for memory or is paused.
    fn session_launch(&self, project: &str, worktree: &str, fresh: bool) -> BackendFuture<u64> {
        if let Err(e) = self.admit_user() {
            return future::ready(Err(e)).boxed();
        }
        let (p, w) = (project.to_string(), worktree.to_string());
        self.session_job(move |se, s| se.launch(s, &p, &w, false, fresh))
    }

    /// Refused on a terminated session, and while recovery restarts the server, waits for
    /// memory or is paused (admitted while it resumes, unless a resume holds the lane);
    /// otherwise closed and launched again, in the worktree's conversation or, with
    /// `fresh`, a new one.
    fn session_restart(&self, project: &str, worktree: &str, fresh: bool) -> BackendFuture<u64> {
        if let Err(e) = self.admit_user() {
            return future::ready(Err(e)).boxed();
        }
        let (p, w) = (project.to_string(), worktree.to_string());
        self.session_job(move |se, s| se.launch(s, &p, &w, true, fresh))
    }

    /// The terminated flag is persisted first and recovery told (even with the server
    /// down), then the pane closed (refused while recovery runs, unless the session
    /// already came back or, while recovery resumes, isn't waiting to be resumed).
    fn session_terminate(&self, project: &str, worktree: &str) -> BackendFuture<()> {
        let (p, w) = (project.to_string(), worktree.to_string());
        self.session_job(move |se, s| se.terminate(s, &p, &w))
    }

    /// Closes the home server's session panes only; refused without one.
    fn stop_all_sessions(&self) -> BackendFuture<()> {
        self.session_job(|se, s| se.stop_all(s))
    }

    /// The home's own server stopped and started again by recovery, which resumes its
    /// sessions; refused without one (this backend never acts on another server) and while
    /// recovery is already restarting or resuming. Not a session job: it hands the restart
    /// to recovery and resolves once recovery took it up (waiting at most
    /// [`PUBLISH_WAIT`]), so a read after it never sees the healthy state from before.
    fn daemon_restart(&self) -> BackendFuture<()> {
        let Some((se, _)) = &self.sessions else {
            return no_sessions(&self.state);
        };
        if let Err(e) = se.refuse_held() {
            return future::ready(Err(e)).boxed();
        }
        let se = Arc::clone(se);
        on_thread(move || {
            let phase = se.gate_phase();
            if matches!(
                phase,
                Phase::Restarting | Phase::Reconciling | Phase::Resuming
            ) {
                return Err(BackendError::Unavailable(rec::RECOVERING.into()));
            }
            let generation = se.user_restart().0;
            let deadline = std::time::Instant::now() + PUBLISH_WAIT;
            while std::time::Instant::now() < deadline {
                let taken = se
                    .recovery()
                    .is_none_or(|r| r.handle.generation() >= generation);
                if taken || se.gate_phase() != Phase::Healthy {
                    break;
                }
                std::thread::sleep(PUBLISH_POLL);
            }
            Ok(())
        })
    }

    /// The home server's Job-scoped stop, through the host's ownership check; refused
    /// without one.
    fn daemon_shutdown(&self) -> BackendFuture<()> {
        self.session_job(|se, s| se.shutdown(s))
    }

    /// Refused: this backend holds no private herdr server, so it has no log of one.
    fn reveal_daemon_log(&self) -> BackendFuture<()> {
        no_private_server()
    }

    /// Recovery skips its remaining waits and checks for this episode ("Resume now");
    /// nothing waits to resume without a server.
    fn recovery_resume_now(&self) -> BackendFuture<()> {
        if let Some(r) = self.recovery_unheld() {
            r.handle.resume_now();
        }
        future::ready(Ok(())).boxed()
    }

    /// Recovery resumes this session ahead of the rest (its pane was brought into view).
    fn recovery_focus(&self, project: &str, worktree: &str) -> BackendFuture<()> {
        if let Some(r) = self.recovery_unheld() {
            r.handle.focus(&SessionKey {
                project: project.to_string(),
                worktree: worktree.to_string(),
            });
        }
        future::ready(Ok(())).boxed()
    }

    /// Recovery starts this session fresh ahead of the rest; `false` when it holds no entry
    /// for it that is not already resuming (the caller then restarts it fresh itself).
    fn recovery_start_fresh(&self, project: &str, worktree: &str) -> BackendFuture<bool> {
        let started = self.recovery_unheld().is_some_and(|r| {
            r.handle.start_fresh(&SessionKey {
                project: project.to_string(),
                worktree: worktree.to_string(),
            })
        });
        future::ready(Ok(started)).boxed()
    }

    /// A read, on any home: the project's store, read-only.
    fn drives_list(&self, project: &str) -> BackendFuture<Vec<DriveView>> {
        let project = project.to_string();
        self.job(move |s| flow_drive::drives(s, &project))
    }

    fn drive(&self, project: &str, driven: &str, action: DriveAction) -> BackendFuture<u32> {
        let (flow, counts) = match action {
            DriveAction::TakeOver => (flow_drive::Action::TakeOver, true),
            DriveAction::Pause { paused } => (flow_drive::Action::Pause(paused), false),
            DriveAction::Release => (flow_drive::Action::Release, false),
        };
        let fut = self.drive_flow(project, driven, flow);
        async move { fut.await.map(|n| if counts { n } else { 0 }) }.boxed()
    }

    /// From now on a drive swap waits for this app's confirm instead of being refused.
    fn drive_swaps_confirmed_here(&self) -> BackendFuture<()> {
        self.state.drive_rt.swaps.set_confirmer();
        future::ready(Ok(())).boxed()
    }

    /// Answered at once: handed to the swap's waiter, or refused when nothing waits.
    fn drive_swap_report(
        &self,
        project: &str,
        request_id: i64,
        report: keitora_surfaces::drive::SwapReport,
    ) -> BackendFuture<()> {
        let r = crate::flows::drive_swap::report(&self.state, project, request_id, report);
        future::ready(r).boxed()
    }

    /// On a home lane, on a thread of its own.
    fn transfer(
        &self,
        project: &str,
        worktree: &str,
        to: CliKind,
        mode: TransferMode,
        jsonl: Option<String>,
    ) -> BackendFuture<TransferOutcome> {
        if let Some(why) = rules::switch_with_transcript_refusal(mode, jsonl.as_deref()) {
            return future::ready(Err(BackendError::Invalid(why))).boxed();
        }
        match mode {
            TransferMode::Transfer => self.transfer_flow(
                project,
                worktree,
                "transferring a session",
                |to| Mode::Transfer { to, jsonl },
                to,
            ),
            TransferMode::Switch => self.transfer_flow(
                project,
                worktree,
                "switching a worktree's agent",
                |to| Mode::Switch { to },
                to,
            ),
        }
    }

    /// A read on a thread of its own, like the transfer: never queued behind a transfer nor
    /// behind the worker's reads, and nothing held or marked.
    fn transfer_preview(
        &self,
        project: &str,
        worktree: &str,
    ) -> BackendFuture<keitora_surfaces::transfer::TransferPreview> {
        let (p, w) = (project.to_string(), worktree.to_string());
        let state = Arc::clone(&self.state);
        on_thread(move || flow_transfer::preview(&state, &p, &w))
    }

    /// Answered at once, from this backend's own transfer registry.
    fn transfer_diagnostics(&self, project: &str, worktree: &str) -> BackendFuture<Option<String>> {
        let text = flow_transfer::diagnostics(&self.state, project, worktree);
        future::ready(Ok(text)).boxed()
    }

    /// Answered at once (never queued behind an import); a no-op once it persisted.
    fn cancel_transfer(&self, project: &str, worktree: &str) -> BackendFuture<()> {
        let r = self
            .state
            .guard
            .require_flows("cancelling a transfer")
            .map(|_| {
                self.state.transfers.request_cancel(project, worktree);
            });
        future::ready(r).boxed()
    }

    /// Answered at once: the worktree takes a new transfer again.
    fn transfer_settled(&self, project: &str, worktree: &str) -> BackendFuture<()> {
        let r = self
            .state
            .guard
            .require_flows("settling a transfer")
            .map(|_| self.state.transfers.settle(project, worktree));
        future::ready(r).boxed()
    }

    /// On a home lane, or one a live transfer moved, typed at most once and at most
    /// 8 KiB; `false` with no handoff pending.
    fn inject_handoff_summary(&self, project: &str, worktree: &str) -> BackendFuture<bool> {
        let key = SessionKey {
            project: project.to_string(),
            worktree: worktree.to_string(),
        };
        match &self.sessions {
            Some(_) => self.session_job(move |_, s| flow_transfer::inject(s, &key)),
            None => self.job(move |s| flow_transfer::inject(s, &key)),
        }
    }
}
