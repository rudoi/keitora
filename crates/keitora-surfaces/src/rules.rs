//! The seam's refusals and the dispatch gate as pure functions, so the live backend and the
//! Demo decide the same things in the same words. The task store's own refusals live in
//! `keitora_tasks::rules`.

use crate::transfer::TransferMode;
use crate::types::{AgentPresence, SessionState, WorktreeSession};

/// What a dispatch may do with a lane now. Only `Go` types; a board dispatch queues on
/// anything else.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Gate {
    /// A running session whose pane runs the worktree's agent, which wrote `idle` and is
    /// not still taking a dispatch just typed into it.
    Go,
    /// No session dispatch can type into (none running, or no row).
    Offline,
    /// The session runs, but its agent hasn't written yet.
    Starting,
    /// The agent wrote something other than `idle` (`busy`, `waiting`, `offline`).
    NotIdle(String),
    /// A dispatch just typed into it, and its agent's turn hasn't been seen yet.
    SendSettling,
    /// The lane's shell runs, but no agent CLI runs in it (a bare shell, or a program that
    /// isn't the worktree's agent).
    NoAgent,
}

/// The [`Gate`] for a lane whose session row (as the rail shows it) is `row`. `live` says
/// the lane has a running pane; `agent` that the pane runs the worktree's agent CLI (a bare
/// shell would run the typed text); `settling` that a dispatch just typed into it still
/// holds it. A row's staleness is no answer: the hooks of an agent no server confirms
/// always read stale, so the pane's own process is what counts.
pub fn dispatch_gate(
    row: Option<&WorktreeSession>,
    live: bool,
    agent: bool,
    settling: bool,
) -> Gate {
    let Some(row) = row.filter(|_| live) else {
        return Gate::Offline;
    };
    if !agent {
        return Gate::NoAgent;
    }
    if row.agent == Some(AgentPresence::Starting) {
        return Gate::Starting;
    }
    if row.state != SessionState::Idle {
        return Gate::NotIdle(row.state.as_str().to_string());
    }
    if settling {
        return Gate::SendSettling;
    }
    Gate::Go
}

/// The refusal of a second transfer or switch of a worktree before the first settled.
pub const TRANSFER_IN_PROGRESS: &str =
    "a transfer or switch is already in progress for this worktree";

/// Why a swap report fails for a swap nothing waits for any more (it timed out, or was
/// answered).
pub const SWAP_NOT_WAITING: &str = "the swap is no longer waiting for Keitora";

/// Why a new project order is refused: it must list every project in `have` exactly once.
pub fn reorder_refusal(order: &[String], have: &[String]) -> Option<String> {
    let mut want: Vec<&str> = order.iter().map(String::as_str).collect();
    let mut have: Vec<&str> = have.iter().map(String::as_str).collect();
    want.sort_unstable();
    have.sort_unstable();
    (want != have).then(|| "the order must list every project once".to_string())
}

/// The refusal of a restart of a lane the user terminated: it is launched, not restarted.
pub fn restart_terminated_refusal(resolved: &str, worktree: &str) -> String {
    format!("{resolved}/{worktree} is terminated; launch it instead")
}

/// Why removing the active project is refused: the user switches to another one first.
pub const REMOVE_ACTIVE_PROJECT: &str = "Switch to another project first";

/// Why the project registered as `key` may not be removed while `active` is the active
/// project's key: the active project stays registered.
pub fn remove_project_refusal(key: &str, active: Option<&str>) -> Option<String> {
    (active == Some(key)).then(|| REMOVE_ACTIVE_PROJECT.to_string())
}

/// Why a herdr pin is refused: a blank path (`None` clears the pin and is no refusal).
pub fn herdr_path_refusal(path: Option<&str>) -> Option<String> {
    path.is_some_and(|p| p.trim().is_empty())
        .then(|| "no herdr path given".to_string())
}

/// Why a transfer call is refused: a switch starts the new agent fresh, so it carries no
/// transcript.
pub fn switch_with_transcript_refusal(mode: TransferMode, jsonl: Option<&str>) -> Option<String> {
    (mode == TransferMode::Switch && jsonl.is_some())
        .then(|| "a switch carries no transcript".to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A session row as the rail shows it: `state` written by a present agent.
    fn row(state: SessionState) -> WorktreeSession {
        let mut row = WorktreeSession::new("proj", "alpha", state);
        row.agent = Some(AgentPresence::Present);
        row
    }

    #[test]
    fn only_a_running_present_idle_agent_takes_a_dispatch() {
        assert_eq!(
            dispatch_gate(Some(&row(SessionState::Idle)), true, true, false),
            Gate::Go
        );
        for state in [
            SessionState::Busy,
            SessionState::Waiting,
            SessionState::Offline,
        ] {
            assert_eq!(
                dispatch_gate(Some(&row(state)), true, true, false),
                Gate::NotIdle(state.as_str().into()),
                "{state:?}"
            );
        }
    }

    #[test]
    fn a_lane_with_no_running_session_is_offline() {
        // A row that says idle, with no running pane: never typed into, agent or not.
        for agent in [true, false] {
            assert_eq!(
                dispatch_gate(Some(&row(SessionState::Idle)), false, agent, false),
                Gate::Offline
            );
            assert_eq!(dispatch_gate(None, true, agent, false), Gate::Offline);
            assert_eq!(dispatch_gate(None, false, agent, false), Gate::Offline);
        }
    }

    /// A stale row is no go on its own: without a running pane it is offline, and with one
    /// the pane's agent and the row's state decide (the hooks of an agent no server
    /// confirms always read stale).
    #[test]
    fn a_stale_row_is_not_a_go() {
        let mut idle = row(SessionState::Idle);
        idle.stale = true;
        idle.agent = None;
        assert_eq!(
            dispatch_gate(Some(&idle), false, true, false),
            Gate::Offline
        );
        assert_eq!(dispatch_gate(Some(&idle), true, true, false), Gate::Go);
        let mut busy = row(SessionState::Busy);
        busy.stale = true;
        assert_eq!(
            dispatch_gate(Some(&busy), true, true, false),
            Gate::NotIdle("busy".into())
        );
    }

    /// A pane whose foreground isn't the worktree's agent (a bare shell, or another
    /// program) never takes a dispatch, however its row reads.
    #[test]
    fn a_bare_shell_lane_is_no_agent() {
        for state in [SessionState::Idle, SessionState::Busy] {
            assert_eq!(
                dispatch_gate(Some(&row(state)), true, false, false),
                Gate::NoAgent,
                "{state:?}"
            );
        }
        let mut starting = row(SessionState::Idle);
        starting.agent = Some(AgentPresence::Starting);
        assert_eq!(
            dispatch_gate(Some(&starting), true, false, false),
            Gate::NoAgent
        );
        assert_eq!(
            dispatch_gate(Some(&row(SessionState::Idle)), true, false, true),
            Gate::NoAgent
        );
    }

    #[test]
    fn a_settling_lane_is_not_ready() {
        let mut starting = row(SessionState::Idle);
        starting.agent = Some(AgentPresence::Starting);
        assert_eq!(
            dispatch_gate(Some(&starting), true, true, false),
            Gate::Starting
        );
        assert_eq!(
            dispatch_gate(Some(&row(SessionState::Idle)), true, true, true),
            Gate::SendSettling
        );
        // Not idle comes first: the turn already started.
        assert_eq!(
            dispatch_gate(Some(&row(SessionState::Busy)), true, true, true),
            Gate::NotIdle("busy".into())
        );
    }

    #[test]
    fn a_reorder_must_list_every_project_once() {
        let have = ["proj".to_string(), "other-proj".to_string()];
        let order = |o: &[&str]| o.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        assert_eq!(
            reorder_refusal(&order(&["other-proj", "proj"]), &have),
            None
        );
        for bad in [
            order(&["proj"]),
            order(&["proj", "proj"]),
            order(&["proj", "other-proj", "my-game"]),
            order(&["proj", "my-game"]),
        ] {
            assert_eq!(
                reorder_refusal(&bad, &have).as_deref(),
                Some("the order must list every project once"),
                "{bad:?}"
            );
        }
    }

    #[test]
    fn only_the_active_project_is_refused_removal() {
        assert_eq!(
            remove_project_refusal("proj", Some("proj")).as_deref(),
            Some(REMOVE_ACTIVE_PROJECT)
        );
        assert_eq!(remove_project_refusal("other-proj", Some("proj")), None);
        assert_eq!(remove_project_refusal("proj", None), None);
    }

    #[test]
    fn a_terminated_lane_is_launched_not_restarted() {
        assert_eq!(
            restart_terminated_refusal("proj", "alpha"),
            "proj/alpha is terminated; launch it instead"
        );
    }

    #[test]
    fn a_blank_herdr_path_is_refused() {
        for blank in ["", "  ", "\t"] {
            assert_eq!(
                herdr_path_refusal(Some(blank)).as_deref(),
                Some("no herdr path given"),
                "{blank:?}"
            );
        }
        assert_eq!(herdr_path_refusal(Some("D:/tools/herdr.exe")), None);
        assert_eq!(herdr_path_refusal(None), None);
    }

    #[test]
    fn a_switch_with_a_transcript_is_refused() {
        assert_eq!(
            switch_with_transcript_refusal(TransferMode::Switch, Some("{}")).as_deref(),
            Some("a switch carries no transcript")
        );
        assert_eq!(
            switch_with_transcript_refusal(TransferMode::Switch, None),
            None
        );
        assert_eq!(
            switch_with_transcript_refusal(TransferMode::Transfer, Some("{}")),
            None
        );
        assert_eq!(
            switch_with_transcript_refusal(TransferMode::Transfer, None),
            None
        );
    }
}
