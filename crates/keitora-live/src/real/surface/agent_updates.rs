//! The live AgentUpdates Surface.

use std::sync::Arc;

use futures::future::{self, FutureExt};
use keitora_surfaces::agent_updates::{AgentUpdatesSnapshot, RunPlan, UpdateSession};
use keitora_surfaces::{BackendFuture, CliKind};

use crate::real::{map_rows, update_session, Exec, State};
use crate::sessions::Sessions;
impl keitora_surfaces::AgentUpdates for Exec {
    fn agent_updates_status(&self) -> BackendFuture<AgentUpdatesSnapshot> {
        self.settings.agent_updates_status()
    }

    fn agent_updates_check(&self, force: bool) -> BackendFuture<AgentUpdatesSnapshot> {
        self.settings.agent_updates_check(force)
    }

    /// Saved in the home's registry.
    fn agent_update_skip(
        &self,
        cli: CliKind,
        version: &str,
    ) -> BackendFuture<AgentUpdatesSnapshot> {
        self.settings.agent_update_skip(cli, version)
    }

    fn agent_update_restart(&self, cli: CliKind) -> BackendFuture<Vec<UpdateSession>> {
        self.settings.agent_update_restart(cli)
    }

    /// Saved in the home's registry.
    fn set_agent_update_check_hours(&self, hours: u32) -> BackendFuture<()> {
        self.settings.set_agent_update_check_hours(hours)
    }

    /// On a home, once the update pane is wired in, through the flow guard.
    fn agent_update_run(&self, cli: CliKind) -> BackendFuture<RunPlan> {
        if let Err(e) = self.refuse_held() {
            return future::ready(Err(e)).boxed();
        }
        self.settings.agent_update_run(cli)
    }

    /// Nothing runs to refuse: always answers, and twice is fine.
    fn agent_update_close(&self) -> BackendFuture<()> {
        self.settings.agent_update_close()
    }

    /// The home's running sessions of `cli`; none without sessions.
    fn agent_update_live_sessions(&self, cli: CliKind) -> BackendFuture<Vec<UpdateSession>> {
        self.job(move |s| {
            let cli = crate::settings::tasks_cli(cli)?;
            Ok(map_rows(s.live_sessions(cli).iter().map(update_session)))
        })
    }

    /// On a home the guard runs flows on (in the app, not while the
    /// user's own app runs, as the update itself): the stop is told first, then each of
    /// `cli`'s running sessions is closed (its live flag cleared, never terminated), on the
    /// session worker.
    fn agent_update_stop(&self, cli: CliKind) -> BackendFuture<Vec<UpdateSession>> {
        let tasks_cli = match crate::settings::tasks_cli(cli) {
            Ok(c) => c,
            Err(e) => return future::ready(Err(e)).boxed(),
        };
        if let Err(e) = self.refuse_held() {
            return future::ready(Err(e)).boxed();
        }
        let updates = self.settings.updates();
        let stop = move |se: Option<&Arc<Sessions>>, s: &State| {
            s.require_update_home(tasks_cli, "stopping sessions for an update")?;
            let keys = s.live_sessions(tasks_cli);
            let stopped = updates.stop_with(tasks_cli, &keys, |k| match se {
                Some(se) => se
                    .stop_session(s, &k.project, &k.worktree)
                    .map_err(|e| e.message().to_string()),
                None => Ok(()),
            });
            let rows: Vec<UpdateSession> = map_rows(stopped);
            Ok(rows)
        };
        match &self.sessions {
            Some(_) => self.session_job(move |se, s| stop(Some(se), s)),
            None => self.job(move |s| stop(None, s)),
        }
    }
}
