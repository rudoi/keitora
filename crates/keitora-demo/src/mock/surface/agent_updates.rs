//! The Demo's AgentUpdates Surface.

use keitora_surfaces::agent_updates::{AgentUpdatesSnapshot, RunPlan, UpdateSession};
use keitora_surfaces::{AgentUpdates, BackendFuture, CliKind};

use crate::mock::{Action, Demo};

impl AgentUpdates for Demo {
    fn agent_updates_status(&self) -> BackendFuture<AgentUpdatesSnapshot> {
        self.read(|st| st.agent.clone())
    }

    fn agent_updates_check(&self, force: bool) -> BackendFuture<AgentUpdatesSnapshot> {
        self.act(Action::AgentUpdatesCheck { force }, |st| {
            Ok(st.agent.clone())
        })
    }

    fn agent_update_skip(
        &self,
        cli: CliKind,
        version: &str,
    ) -> BackendFuture<AgentUpdatesSnapshot> {
        let version = version.to_string();
        self.act(
            Action::AgentUpdateSkip {
                cli,
                version: version.clone(),
            },
            move |st| Ok(st.skip_agent(cli, &version)),
        )
    }

    fn agent_update_restart(&self, cli: CliKind) -> BackendFuture<Vec<UpdateSession>> {
        self.act(Action::AgentUpdateRestart { cli }, move |st| {
            Ok(st.restart_agent(cli))
        })
    }

    fn set_agent_update_check_hours(&self, hours: u32) -> BackendFuture<()> {
        self.act(Action::SetAgentUpdateCheckHours { hours }, move |st| {
            st.agent_check_hours = Some(hours);
            Ok(())
        })
    }

    fn agent_update_run(&self, cli: CliKind) -> BackendFuture<RunPlan> {
        self.act(Action::AgentUpdateRun { cli }, move |st| st.run_agent(cli))
    }

    fn agent_update_close(&self) -> BackendFuture<()> {
        self.act(Action::AgentUpdateClose, |st| {
            st.close_agent_run();
            Ok(())
        })
    }

    fn agent_update_live_sessions(&self, cli: CliKind) -> BackendFuture<Vec<UpdateSession>> {
        self.read(move |st| st.live_sessions_of(cli))
    }

    fn agent_update_stop(&self, cli: CliKind) -> BackendFuture<Vec<UpdateSession>> {
        self.act(Action::AgentUpdateStop { cli }, move |st| {
            Ok(st.stop_agent(cli))
        })
    }
}
