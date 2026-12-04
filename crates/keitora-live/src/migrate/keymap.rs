//! The old app's `keymap.json`: which pane ran which worktree. Both of its formats, read
//! strictly; anything else is an error, and the panes are then matched by folder alone.

use serde::Deserialize;

/// Its name in the old app's herdr folder.
pub const FILE: &str = "keymap.json";

#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
pub struct Entry {
    /// The resolved project name.
    pub project: String,
    pub worktree: String,
    pub workspace_id: String,
    pub pane_id: String,
    pub terminal_id: String,
    #[serde(default)]
    pub cwd: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
pub struct Instance {
    pub pid: u32,
    /// Seconds since 1970.
    pub start_time: u64,
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
struct Name {
    project: String,
    worktree: String,
}

#[derive(Deserialize)]
struct Version2 {
    version: u32,
    #[serde(default)]
    instance: Option<Instance>,
    #[serde(default)]
    should_be_running: Vec<Name>,
    #[serde(default)]
    entries: Vec<Entry>,
    #[serde(default)]
    reserved: Vec<Entry>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Keymap {
    /// The server it was written for; an older file names none.
    pub instance: Option<Instance>,
    /// The sessions the old app would bring back, by project and worktree.
    pub wanted: Vec<(String, String)>,
    /// Every pane it knows, the app's own utility panes included.
    pub entries: Vec<Entry>,
}

pub fn parse(bytes: &[u8]) -> Result<Keymap, String> {
    let file = match serde_json::from_slice::<Version2>(bytes) {
        Ok(f) if f.version == 2 => f,
        Ok(f) => return Err(format!("its version is {}", f.version)),
        Err(_) => Version2 {
            version: 1,
            instance: None,
            should_be_running: Vec::new(),
            entries: serde_json::from_slice::<Vec<Entry>>(bytes).map_err(|e| e.to_string())?,
            reserved: Vec::new(),
        },
    };
    let mut wanted: Vec<(String, String)> = file
        .should_be_running
        .into_iter()
        .map(|n| (n.project, n.worktree))
        .chain(
            file.entries
                .iter()
                .map(|e| (e.project.clone(), e.worktree.clone())),
        )
        .collect();
    wanted.sort();
    wanted.dedup();
    Ok(Keymap {
        instance: file.instance,
        wanted,
        entries: file.entries.into_iter().chain(file.reserved).collect(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const ENTRY: &str = r#"{"project":"proj","worktree":"alpha","workspace_id":"w1",
        "pane_id":"w1:p1","terminal_id":"t1","gen":4,"cwd":"/Users/x/proj/alpha",
        "server_generation":3}"#;

    #[test]
    fn both_formats_read() {
        let v2 = format!(
            r#"{{"version":2,"instance":{{"pid":42,"start_time":100}},"generation":3,
                "should_be_running":[{{"project":"proj","worktree":"bravo"}}],
                "entries":[{ENTRY}],"reserved":[{ENTRY}]}}"#
        );
        let k = parse(v2.as_bytes()).unwrap();
        let instance = Instance {
            pid: 42,
            start_time: 100,
        };
        assert_eq!(k.instance, Some(instance));
        let name = |w: &str| ("proj".to_string(), w.to_string());
        assert_eq!(k.wanted, [name("alpha"), name("bravo")]);
        assert_eq!(k.entries.len(), 2);
        assert_eq!(k.entries[0].terminal_id, "t1");

        let v1 = parse(format!("[{ENTRY}]").as_bytes()).unwrap();
        assert_eq!((v1.instance, v1.wanted), (None, vec![name("alpha")]));
        assert_eq!(v1.entries[0], k.entries[0]);
    }

    #[test]
    fn anything_else_is_refused() {
        for text in [
            "",
            "nope",
            "{}",
            r#"{"version":3}"#,
            r#"{"version":2,"entries":[{"project":1}]}"#,
            r#"[{"project":"proj"}]"#,
            r#"{"version":2,"instance":{"pid":"x","start_time":1}}"#,
        ] {
            assert!(parse(text.as_bytes()).is_err(), "{text}");
        }
    }
}
