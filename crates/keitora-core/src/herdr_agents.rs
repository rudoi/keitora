//! herdr's `agent list` output, parsed: one [`AgentInfo`] per entry, with the agent session
//! herdr recorded for its pane.

use serde_json::Value;

/// The agent session herdr recorded for a pane (`agent_session` in `pane list`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AgentSession {
    /// Who reported it, e.g. `"herdr:claude"`.
    pub source: String,
    /// The agent the session belongs to (`"claude"`, `"codex"`).
    pub agent: String,
    pub kind: AgentSessionKind,
    /// The session id (for [`AgentSessionKind::Id`]) or transcript path.
    pub value: String,
}
/// What [`AgentSession::value`] holds.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AgentSessionKind {
    Id,
    Path,
}
/// One `herdr agent list` entry (the subset Keitora uses). Only `pane_id` is
/// required; every other field has a default when herdr omits it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AgentInfo {
    pub pane_id: String,
    /// The pane's terminal id; `""` when absent.
    pub terminal_id: String,
    pub agent: Option<String>,
    /// `idle | working | blocked | done | unknown`, verbatim; `"unknown"` if absent.
    pub agent_status: String,
    /// herdr is still launching the agent; `false` when absent.
    pub launch_pending: bool,
    /// Whether the agent accepts input yet; `None` when herdr does not say.
    pub interactive_ready: Option<bool>,
    /// herdr skipped screen-based status detection for this pane; `false` when absent.
    pub screen_detection_skipped: bool,
    /// Identifies the idle transition that completed work; `None` when absent
    /// or JSON `null`. Compare for change, never assume `+1` steps.
    pub completion_seq: Option<u64>,
    /// Bumped by herdr on each agent state change; `0` when absent.
    pub state_change_seq: u64,
    /// The agent session herdr recorded for the pane.
    pub agent_session: Option<AgentSession>,
    /// herdr's revision of this entry; `0` when absent.
    pub revision: u64,
    /// The name the agent was started with; absent for agents herdr did not
    /// start by name.
    pub name: Option<String>,
    /// herdr's pane cwd (not `foreground_cwd`, which follows the shell).
    pub cwd: Option<String>,
}
/// Parse a pane's `agent_session` object. `None` if a field is missing or `kind` is
/// neither `"id"` nor `"path"`.
pub fn parse_agent_session(value: &Value) -> Option<AgentSession> {
    let field = |key: &str| value.get(key).and_then(Value::as_str).map(str::to_string);
    let kind = match value.get("kind").and_then(Value::as_str)? {
        "id" => AgentSessionKind::Id,
        "path" => AgentSessionKind::Path,
        _ => return None,
    };
    Some(AgentSession {
        source: field("source")?,
        agent: field("agent")?,
        kind,
        value: field("value")?,
    })
}
/// Parse one `agent list` entry; `None` if `pane_id` is missing. Other fields
/// default (`agent_status` → "unknown", `launch_pending` → false).
pub fn parse_agent_info(value: &Value) -> Option<AgentInfo> {
    let flag = |key: &str| value.get(key).and_then(Value::as_bool);
    let count = |key: &str| value.get(key).and_then(Value::as_u64);
    Some(AgentInfo {
        pane_id: value.get("pane_id")?.as_str()?.to_string(),
        terminal_id: value
            .get("terminal_id")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string(),
        agent: value
            .get("agent")
            .and_then(Value::as_str)
            .map(str::to_string),
        agent_status: value
            .get("agent_status")
            .and_then(Value::as_str)
            .unwrap_or("unknown")
            .to_string(),
        launch_pending: flag("launch_pending").unwrap_or(false),
        interactive_ready: flag("interactive_ready"),
        screen_detection_skipped: flag("screen_detection_skipped").unwrap_or(false),
        completion_seq: count("completion_seq"),
        state_change_seq: count("state_change_seq").unwrap_or(0),
        agent_session: value.get("agent_session").and_then(parse_agent_session),
        revision: count("revision").unwrap_or(0),
        name: value
            .get("name")
            .and_then(Value::as_str)
            .map(str::to_string),
        cwd: value.get("cwd").and_then(Value::as_str).map(str::to_string),
    })
}
/// Parse a full `agent list` response (`/result/agents`), skipping bad entries.
pub fn parse_agent_list(value: &Value) -> Vec<AgentInfo> {
    value
        .pointer("/result/agents")
        .and_then(Value::as_array)
        .map(|a| a.iter().filter_map(parse_agent_info).collect())
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_agent_list_full_and_tolerant() {
        let v: Value = serde_json::from_str(
            r#"{"id":"cli:agent:list","result":{"type":"agent_list","agents":[
              {"pane_id":"w1:p1","agent":"claude","agent_status":"working","launch_pending":true,"terminal_id":"t"},
              {"pane_id":"w1:p2"},
              {"agent_status":"idle"}
            ]}}"#,
        )
        .unwrap();
        let agents = parse_agent_list(&v);
        assert_eq!(agents.len(), 2, "entry without pane_id skipped");
        assert_eq!(
            agents[0],
            AgentInfo {
                pane_id: "w1:p1".into(),
                terminal_id: "t".into(),
                agent: Some("claude".into()),
                agent_status: "working".into(),
                launch_pending: true,
                interactive_ready: None,
                screen_detection_skipped: false,
                completion_seq: None,
                state_change_seq: 0,
                agent_session: None,
                revision: 0,
                name: None,
                cwd: None,
            }
        );
        assert_eq!(agents[1].agent, None);
        assert_eq!(agents[1].agent_status, "unknown");
        assert!(!agents[1].launch_pending);
    }

    #[test]
    fn parse_agent_info_reads_name_and_cwd_from_a_real_shape_entry() {
        let v: Value = serde_json::from_str(
            r#"{"agent":"claude","agent_session":{"agent":"claude","kind":"id","source":"herdr:claude","value":"sess-1"},"agent_status":"idle","cwd":"/Users/me/code/proj","foreground_cwd":"/Users/me/code/proj/sub","interactive_ready":true,"name":"claude-1a2b3c4d","pane_id":"w3:p1","revision":3,"state_change_seq":7,"tab_id":"w3:t1","terminal_id":"term_abc","terminal_title":"Claude Code","workspace_id":"w3"}"#,
        )
        .unwrap();
        let info = parse_agent_info(&v).unwrap();
        assert_eq!(
            info,
            AgentInfo {
                pane_id: "w3:p1".into(),
                terminal_id: "term_abc".into(),
                agent: Some("claude".into()),
                agent_status: "idle".into(),
                launch_pending: false,
                interactive_ready: Some(true),
                screen_detection_skipped: false,
                completion_seq: None,
                state_change_seq: 7,
                agent_session: Some(AgentSession {
                    source: "herdr:claude".into(),
                    agent: "claude".into(),
                    kind: AgentSessionKind::Id,
                    value: "sess-1".into(),
                }),
                revision: 3,
                name: Some("claude-1a2b3c4d".into()),
                cwd: Some("/Users/me/code/proj".into()),
            }
        );
    }

    #[test]
    fn parse_agent_info_reads_seqs_readiness_and_identity() {
        let v: Value = serde_json::from_str(
            r#"{"agent":"claude","agent_session":{"agent":"claude","kind":"id","source":"herdr:claude","value":"sess-1"},"agent_status":"idle","completion_seq":4,"cwd":"/Users/me/code/proj","foreground_cwd":"/Users/me/code/proj/sub","interactive_ready":true,"launch_pending":false,"name":"claude-1a2b3c4d","pane_id":"w3:p1","revision":3,"screen_detection_skipped":true,"state_change_seq":7,"tab_id":"w3:t1","terminal_id":"term_abc","terminal_title":"Claude Code","workspace_id":"w3"}"#,
        )
        .unwrap();
        let info = parse_agent_info(&v).unwrap();
        assert_eq!(info.completion_seq, Some(4));
        assert_eq!(info.state_change_seq, 7);
        assert_eq!(info.interactive_ready, Some(true));
        assert!(info.screen_detection_skipped);
        assert!(!info.launch_pending);
        assert_eq!(info.terminal_id, "term_abc");
        assert_eq!(info.revision, 3);
        assert_eq!(info.agent_session.unwrap().value, "sess-1");
    }

    #[test]
    fn parse_agent_info_defaults_optional_fields() {
        let v: Value =
            serde_json::from_str(r#"{"pane_id":"w1:p1","agent_status":"idle"}"#).unwrap();
        let info = parse_agent_info(&v).unwrap();
        assert_eq!(info.terminal_id, "");
        assert_eq!(info.completion_seq, None);
        assert_eq!(info.state_change_seq, 0);
        assert_eq!(info.interactive_ready, None);
        assert!(!info.screen_detection_skipped);
        assert!(!info.launch_pending);
        assert_eq!(info.agent_session, None);
        assert_eq!(info.revision, 0);
    }

    #[test]
    fn parse_agent_info_null_completion_seq_is_none() {
        let null: Value =
            serde_json::from_str(r#"{"pane_id":"w1:p1","completion_seq":null}"#).unwrap();
        assert_eq!(parse_agent_info(&null).unwrap().completion_seq, None);
        let missing: Value = serde_json::from_str(r#"{"pane_id":"w1:p1"}"#).unwrap();
        assert_eq!(parse_agent_info(&missing).unwrap().completion_seq, None);
        let zero: Value =
            serde_json::from_str(r#"{"pane_id":"w1:p1","completion_seq":0}"#).unwrap();
        assert_eq!(parse_agent_info(&zero).unwrap().completion_seq, Some(0));
    }

    #[test]
    fn parse_agent_info_launch_pending_absent_is_false() {
        let v: Value =
            serde_json::from_str(r#"{"pane_id":"w1:p1","interactive_ready":false}"#).unwrap();
        let info = parse_agent_info(&v).unwrap();
        assert!(!info.launch_pending);
        assert_eq!(info.interactive_ready, Some(false));
    }

    #[test]
    fn parse_agent_info_bad_agent_session_is_none() {
        let v: Value = serde_json::from_str(
            r#"{"pane_id":"w1:p1","agent_session":{"agent":"claude","kind":"bogus","source":"herdr:claude","value":"s"}}"#,
        )
        .unwrap();
        assert_eq!(parse_agent_info(&v).unwrap().agent_session, None);
    }

    #[test]
    fn parse_agent_list_empty_or_missing_is_empty() {
        let v: Value = serde_json::from_str(r#"{"result":{"agents":[]}}"#).unwrap();
        assert!(parse_agent_list(&v).is_empty());
        assert!(parse_agent_list(&Value::Null).is_empty());
    }
}
