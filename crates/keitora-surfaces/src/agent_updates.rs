//! The agent CLI updates' wire types: the `agent_updates_status` reply and the
//! `agent-updates://…` event payloads (`src/lib/agentUpdates.ts`).

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::types::{CliKind, CLI_KINDS};

/// How a CLI was installed, as far as Keitora can tell.
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum InstallKind {
    Npm,
    Brew,
    Native,
    Unknown,
}

/// One CLI's update state.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum AgentUpdateState {
    Unchecked,
    NotInstalled,
    Unknown,
    UpToDate,
    Available {
        installed: String,
        latest: String,
        /// What Keitora runs to update; `None` means there is no Update button.
        command: Option<String>,
    },
    Skipped {
        latest: String,
    },
}

/// One CLI's update picture.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
pub struct AgentUpdateEntry {
    pub cli: CliKind,
    pub state: AgentUpdateState,
    pub installed: Option<String>,
    pub latest: Option<String>,
    /// The executable checked (`None` when not found).
    pub exe: Option<String>,
    pub install_kind: Option<InstallKind>,
    pub command: Option<String>,
    /// The command to show the user (the run command, or a suggestion for their own
    /// terminal when there is none).
    pub guidance: Option<String>,
}

impl AgentUpdateEntry {
    /// Not checked yet: every other field empty.
    pub fn unchecked(cli: CliKind) -> Self {
        AgentUpdateEntry {
            cli,
            state: AgentUpdateState::Unchecked,
            installed: None,
            latest: None,
            exe: None,
            install_kind: None,
            command: None,
            guidance: None,
        }
    }
}

/// A session by name, as panes are keyed.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq, Hash)]
pub struct UpdateSession {
    pub project: String,
    pub worktree: String,
}

/// A session stopped so its CLI could be updated, kept until it is restarted.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
pub struct StoppedSession {
    #[serde(flatten)]
    pub session: UpdateSession,
    pub cli: CliKind,
}

/// The `agent_updates_status` reply and the `agent-updates://status` payload.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
pub struct AgentUpdatesSnapshot {
    /// One entry per provider.
    pub agents: BTreeMap<CliKind, AgentUpdateEntry>,
    /// RFC 3339 time of the last completed check.
    pub checked_at: Option<String>,
    pub stopped: Vec<StoppedSession>,
    /// The CLI whose update is running, if any.
    pub running: Option<CliKind>,
}

impl Default for AgentUpdatesSnapshot {
    /// One `Unchecked` entry per provider, nothing else.
    fn default() -> Self {
        AgentUpdatesSnapshot {
            agents: CLI_KINDS
                .into_iter()
                .map(|cli| (cli, AgentUpdateEntry::unchecked(cli)))
                .collect(),
            checked_at: None,
            stopped: Vec::new(),
            running: None,
        }
    }
}

/// How an update run ended.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum RunOutcome {
    Updated { from: Option<String>, to: String },
    Unchanged { version: Option<String> },
    Failed { code: i32, hint: Option<String> },
    TimedOut,
}

/// The `agent-updates://run` payload.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
pub struct AgentRunEvent {
    pub cli: CliKind,
    pub outcome: RunOutcome,
}

/// The `agent_update_run` reply: the update running in the reserved pane, as shown to the
/// user (never typed), and where it runs.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
pub struct RunPlan {
    pub command: String,
    pub cwd: String,
}

/// The `agent-updates://stop` and `agent-updates://restart` payload.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
pub struct AgentSessionsEvent {
    pub cli: CliKind,
    pub keys: Vec<UpdateSession>,
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;
    use CliKind::*;

    fn available(installed: &str, latest: &str, command: Option<&str>) -> AgentUpdateState {
        AgentUpdateState::Available {
            installed: installed.into(),
            latest: latest.into(),
            command: command.map(Into::into),
        }
    }

    /// The default snapshot has one unchecked entry per provider and nothing else.
    #[test]
    fn the_default_snapshot_is_unchecked_per_provider() {
        let s = AgentUpdatesSnapshot::default();
        assert_eq!(s.agents.keys().copied().collect::<Vec<_>>(), CLI_KINDS);
        assert!(s
            .agents
            .values()
            .all(|e| *e == AgentUpdateEntry::unchecked(e.cli)));
        assert_eq!((s.checked_at, s.stopped.len(), s.running), (None, 0, None));
    }

    /// The wire fixtures parse and write back unchanged.
    #[test]
    fn state_outcome_and_kind_wire_shapes_round_trip() {
        let state = json!({"type": "available", "installed": "0.160.0", "latest": "0.163.0", "command": null});
        let s: AgentUpdateState = serde_json::from_value(state.clone()).unwrap();
        assert_eq!(s, available("0.160.0", "0.163.0", None));
        assert_eq!(serde_json::to_value(&s).unwrap(), state);
        let ni = json!({"type": "not_installed"});
        let s: AgentUpdateState = serde_json::from_value(ni.clone()).unwrap();
        assert_eq!(serde_json::to_value(&s).unwrap(), ni);
        let failed = json!({"type": "failed", "code": 1, "hint": null});
        let o: RunOutcome = serde_json::from_value(failed.clone()).unwrap();
        assert_eq!(
            o,
            RunOutcome::Failed {
                code: 1,
                hint: None
            }
        );
        assert_eq!(serde_json::to_value(&o).unwrap(), failed);
        let k: InstallKind = serde_json::from_value(json!("npm")).unwrap();
        assert_eq!(serde_json::to_value(k).unwrap(), json!("npm"));
    }

    /// A whole snapshot, with a flattened stopped session, parses and writes back unchanged.
    #[test]
    fn snapshot_wire_shape_round_trips() {
        let unchecked = |cli: &str| {
            json!({"cli": cli, "state": {"type": "unchecked"}, "installed": null, "latest": null,
                   "exe": null, "install_kind": null, "command": null, "guidance": null})
        };
        let v = json!({
            "agents": {
                "claude": unchecked("claude"),
                "codex": unchecked("codex"),
                "antigravity": unchecked("antigravity"),
            },
            "checked_at": "2026-11-18T00:00:00Z",
            "stopped": [{"project": "proj", "worktree": "alpha", "cli": "codex"}],
            "running": "claude",
        });
        let s: AgentUpdatesSnapshot = serde_json::from_value(v.clone()).unwrap();
        assert_eq!(s.stopped[0].session.worktree, "alpha");
        assert_eq!(s.running, Some(Claude));
        assert_eq!(serde_json::to_value(&s).unwrap(), v);
        let run =
            json!({"cli": "codex", "outcome": {"type": "updated", "from": null, "to": "1.0"}});
        let e: AgentRunEvent = serde_json::from_value(run.clone()).unwrap();
        assert_eq!(serde_json::to_value(&e).unwrap(), run);
    }
}
