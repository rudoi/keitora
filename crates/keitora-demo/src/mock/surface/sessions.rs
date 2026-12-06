//! The Demo's Sessions Surface.

use futures::future::{self, FutureExt};
use keitora_surfaces::drive::{DriveAction, SwapReport};
use keitora_surfaces::rules::{self as seam, SWAP_NOT_WAITING};
use keitora_surfaces::transfer::{TransferMode, TransferOutcome, TransferPreview};
use keitora_surfaces::{
    BackendError, BackendFuture, CliKind, DaemonInfo, DaemonRecovery, DaemonStats, DriveView,
    SessionHint, Sessions, WorktreeActivity, WorktreeSession,
};

use crate::mock::{undriven, Action, Demo, State};

impl Sessions for Demo {
    fn sessions_list(&self) -> BackendFuture<Vec<WorktreeSession>> {
        self.read(|st| {
            st.ready_project()
                .map(|p| p.sessions.clone())
                .unwrap_or_default()
        })
    }

    fn worktree_activity(&self) -> BackendFuture<Vec<WorktreeActivity>> {
        self.gated_read(
            |st| &mut st.activity_reads,
            "WorktreeActivity",
            |st| {
                Ok(st
                    .projects
                    .iter()
                    .flat_map(|p| p.activity.iter().cloned())
                    .collect())
            },
        )
    }

    fn daemon_status(&self) -> BackendFuture<DaemonInfo> {
        let v = {
            let mut st = self.inner.lock();
            st.status_reads += 1;
            st.daemon.clone()
        };
        future::ready(Ok(v)).boxed()
    }

    fn daemon_stats(&self) -> BackendFuture<DaemonStats> {
        self.read(|st| st.stats.clone())
    }

    fn daemon_recovery(&self) -> BackendFuture<DaemonRecovery> {
        self.read(|st| st.recovery.clone())
    }

    fn daemon_list_sessions(&self) -> BackendFuture<Vec<SessionHint>> {
        self.read(State::hints)
    }

    fn session_launch(&self, project: &str, worktree: &str, fresh: bool) -> BackendFuture<u64> {
        let (p, w) = (project.to_string(), worktree.to_string());
        self.act(
            Action::SessionLaunch {
                project: p.clone(),
                worktree: w.clone(),
                fresh,
            },
            move |st| st.launch(&p, &w, false, fresh),
        )
    }

    fn session_restart(&self, project: &str, worktree: &str, fresh: bool) -> BackendFuture<u64> {
        let (p, w) = (project.to_string(), worktree.to_string());
        self.act(
            Action::SessionRestart {
                project: p.clone(),
                worktree: w.clone(),
                fresh,
            },
            move |st| st.launch(&p, &w, true, fresh),
        )
    }

    fn session_terminate(&self, project: &str, worktree: &str) -> BackendFuture<()> {
        let (p, w) = (project.to_string(), worktree.to_string());
        self.act(
            Action::SessionTerminate {
                project: p.clone(),
                worktree: w.clone(),
            },
            move |st| st.terminate(&p, &w),
        )
    }

    fn stop_all_sessions(&self) -> BackendFuture<()> {
        self.act(Action::StopAllSessions, State::stop_all_sessions)
    }

    fn daemon_restart(&self) -> BackendFuture<()> {
        self.act(Action::DaemonRestart, State::daemon_restart)
    }

    fn daemon_shutdown(&self) -> BackendFuture<()> {
        self.act(Action::DaemonShutdown, State::daemon_shutdown)
    }

    fn reveal_daemon_log(&self) -> BackendFuture<()> {
        self.record(Action::RevealDaemonLog)
    }

    fn recovery_resume_now(&self) -> BackendFuture<()> {
        self.act(Action::RecoveryResumeNow, |st| {
            st.resume_now();
            Ok(())
        })
    }

    fn recovery_focus(&self, project: &str, worktree: &str) -> BackendFuture<()> {
        let (p, w) = (project.to_string(), worktree.to_string());
        self.act(
            Action::RecoveryFocus {
                project: p.clone(),
                worktree: w.clone(),
            },
            move |st| {
                st.recovery_focus(&p, &w, false);
                Ok(())
            },
        )
    }

    fn recovery_start_fresh(&self, project: &str, worktree: &str) -> BackendFuture<bool> {
        let (p, w) = (project.to_string(), worktree.to_string());
        self.act(
            Action::RecoveryStartFresh {
                project: p.clone(),
                worktree: w.clone(),
            },
            move |st| Ok(st.recovery_focus(&p, &w, true)),
        )
    }

    fn drives_list(&self, project: &str) -> BackendFuture<Vec<DriveView>> {
        let project = project.to_string();
        self.try_read(move |st| {
            let i = st.idx_by_resolved(&project)?;
            Ok(st.projects[i].drives.clone())
        })
    }

    fn drive(&self, project: &str, driven: &str, action: DriveAction) -> BackendFuture<u32> {
        let (p, d) = (project.to_string(), driven.to_string());
        self.act(
            Action::Drive {
                project: p.clone(),
                driven: d.clone(),
                action,
            },
            move |st| match action {
                DriveAction::TakeOver => st.take_over_drive(&p, &d),
                DriveAction::Pause { paused } => st
                    .drive_pause(&p, &d, paused)
                    .map(|()| 0)
                    .map_err(|e| undriven(e, &d)),
                DriveAction::Release => {
                    st.end_drive(&p, &d).map(|_| 0).map_err(|e| undriven(e, &d))
                }
            },
        )
    }

    fn drive_swaps_confirmed_here(&self) -> BackendFuture<()> {
        self.act(Action::DriveSwapsConfirmedHere, |_| Ok(()))
    }

    fn drive_swap_report(
        &self,
        project: &str,
        request_id: i64,
        report: SwapReport,
    ) -> BackendFuture<()> {
        let p = project.to_string();
        self.act(
            Action::DriveSwapReport {
                project: p.clone(),
                request_id,
                report: report.clone(),
            },
            move |st| {
                let key = (p, request_id);
                if !st.swaps_waiting.contains(&key) {
                    return Err(BackendError::Unavailable(SWAP_NOT_WAITING.into()));
                }
                if report != SwapReport::Accepted {
                    st.swaps_waiting.remove(&key);
                }
                Ok(())
            },
        )
    }

    fn transfer(
        &self,
        project: &str,
        worktree: &str,
        to: CliKind,
        mode: TransferMode,
        jsonl: Option<String>,
    ) -> BackendFuture<TransferOutcome> {
        if let Some(why) = seam::switch_with_transcript_refusal(mode, jsonl.as_deref()) {
            return future::ready(Err(BackendError::Invalid(why))).boxed();
        }
        let action = Action::Transfer {
            project: project.to_string(),
            worktree: worktree.to_string(),
            to,
            mode,
            jsonl,
        };
        self.transfer_flow(action, project, worktree, to, mode)
    }

    fn transfer_preview(&self, project: &str, worktree: &str) -> BackendFuture<TransferPreview> {
        let (p, w) = (project.to_string(), worktree.to_string());
        self.act(
            Action::TransferPreview {
                project: p.clone(),
                worktree: w.clone(),
            },
            move |st| st.transfer_preview(&p, &w),
        )
    }

    fn transfer_diagnostics(&self, project: &str, worktree: &str) -> BackendFuture<Option<String>> {
        self.act(
            Action::TransferDiagnostics {
                project: project.to_string(),
                worktree: worktree.to_string(),
            },
            |st| Ok(st.transfer_diagnostics.clone()),
        )
    }

    fn cancel_transfer(&self, project: &str, worktree: &str) -> BackendFuture<()> {
        let (p, w) = (project.to_string(), worktree.to_string());
        self.act(
            Action::CancelTransfer {
                project: p.clone(),
                worktree: w.clone(),
            },
            move |st| {
                st.cancel_transfer(&p, &w);
                Ok(())
            },
        )
    }

    fn transfer_settled(&self, project: &str, worktree: &str) -> BackendFuture<()> {
        let (p, w) = (project.to_string(), worktree.to_string());
        self.act(
            Action::TransferSettled {
                project: p.clone(),
                worktree: w.clone(),
            },
            move |st| {
                st.settle_transfer(&p, &w);
                Ok(())
            },
        )
    }

    fn inject_handoff_summary(&self, project: &str, worktree: &str) -> BackendFuture<bool> {
        let (p, w) = (project.to_string(), worktree.to_string());
        self.act(
            Action::InjectHandoff {
                project: p.clone(),
                worktree: w.clone(),
            },
            move |st| Ok(st.inject_handoff(&p, &w)),
        )
    }
}
