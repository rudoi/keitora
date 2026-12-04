//! The old server's pane list, read whole or not at all: one entry that can't be read makes
//! the list useless, since a pane nobody saw would be closed with the server.

use serde_json::Value;

/// What an agent reported of itself.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AgentSession {
    pub source: String,
    pub kind: String,
    pub value: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OldPane {
    pub workspace_id: String,
    pub pane_id: String,
    pub terminal_id: String,
    /// Empty when the server doesn't know it.
    pub cwd: String,
    pub agent: Option<String>,
    pub agent_session: Option<AgentSession>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct PaneList(pub Vec<OldPane>);

/// A text field that may be missing.
fn optional(v: &Value, name: &str) -> Result<Option<String>, String> {
    match v.get(name) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(s)) => Ok(Some(s.clone()).filter(|s| !s.is_empty())),
        Some(_) => Err(format!("a pane's {name} is no text")),
    }
}

fn needed(v: &Value, name: &str) -> Result<String, String> {
    optional(v, name)?.ok_or_else(|| format!("a pane has no {name}"))
}

fn pane(v: &Value) -> Result<OldPane, String> {
    let session = match v.get("agent_session") {
        None | Some(Value::Null) => None,
        Some(s @ Value::Object(_)) => Some(AgentSession {
            source: optional(s, "source")?.unwrap_or_default(),
            kind: optional(s, "kind")?.unwrap_or_default(),
            value: optional(s, "value")?.unwrap_or_default(),
        }),
        Some(_) => return Err("a pane's agent_session can't be read".into()),
    };
    Ok(OldPane {
        workspace_id: needed(v, "workspace_id")?,
        pane_id: needed(v, "pane_id")?,
        terminal_id: needed(v, "terminal_id")?,
        cwd: optional(v, "cwd")?.unwrap_or_default(),
        agent: optional(v, "agent")?,
        agent_session: session,
    })
}

pub fn parse(text: &str) -> Result<PaneList, String> {
    let v: Value = serde_json::from_str(text).map_err(|e| format!("its pane list: {e}"))?;
    let panes = v
        .pointer("/result/panes")
        .and_then(Value::as_array)
        .ok_or("its pane list has no panes")?;
    let panes: Vec<OldPane> = panes.iter().map(pane).collect::<Result<_, _>>()?;
    let mut ids: Vec<&str> = panes.iter().map(|p| p.pane_id.as_str()).collect();
    ids.sort_unstable();
    if ids.windows(2).any(|w| w[0] == w[1]) {
        return Err("its pane list names a pane twice".into());
    }
    Ok(PaneList(panes))
}

#[cfg(test)]
mod tests {
    use super::*;

    const SHELL: &str =
        r#"{"workspace_id":"w1","pane_id":"w1:p1","terminal_id":"t1","cwd":"/Users/x"}"#;
    const AGENT: &str = r#"{"workspace_id":"w1","pane_id":"w1:p2","terminal_id":"t2",
        "cwd":"/Users/x","agent":"claude","agent_status":"idle","new":1,
        "agent_session":{"source":"herdr:claude","agent":"claude","kind":"id","value":"c-1"}}"#;

    fn list(panes: &[&str]) -> String {
        format!(r#"{{"id":"1","result":{{"panes":[{}]}}}}"#, panes.join(","))
    }

    #[test]
    fn a_whole_list_reads() {
        let got = parse(&list(&[SHELL, AGENT])).unwrap().0;
        assert_eq!(
            (got[0].agent.clone(), got[0].agent_session.clone()),
            (None, None)
        );
        assert_eq!(got[1].agent.as_deref(), Some("claude"));
        let want = AgentSession {
            source: "herdr:claude".into(),
            kind: "id".into(),
            value: "c-1".into(),
        };
        assert_eq!(got[1].agent_session, Some(want));
        assert_eq!(parse(&list(&[])), Ok(PaneList::default()));
    }

    #[test]
    fn one_unreadable_entry_refuses_the_list() {
        for bad in [
            "1",
            "{}",
            r#"{"workspace_id":"w1","pane_id":"p","cwd":"/x"}"#,
            r#"{"workspace_id":"w1","pane_id":"","terminal_id":"t","cwd":"/x"}"#,
            r#"{"workspace_id":"w1","pane_id":"p","terminal_id":"t","cwd":1}"#,
            r#"{"workspace_id":"w1","pane_id":"p","terminal_id":"t","agent":{}}"#,
            r#"{"workspace_id":"w1","pane_id":"p","terminal_id":"t","agent_session":"c"}"#,
            SHELL,
        ] {
            assert!(parse(&list(&[SHELL, bad])).is_err(), "{bad}");
        }
        for bad in [
            "",
            "x",
            "{}",
            r#"{"error":{"code":"x"}}"#,
            r#"{"result":{"panes":{}}}"#,
        ] {
            assert!(parse(bad).is_err(), "{bad}");
        }
    }
}
