//! Where the move stands, on disk: `<data>/migration.json`. Written whole and synced before
//! and after every step that matters, so an interrupted move is safe to repeat. A journal
//! this build can't read whole is left as it is, and nothing is moved.

use std::collections::BTreeMap;
use std::io;
use std::path::{Path, PathBuf};

use keitora_tasks::CliKind;
use serde::{Deserialize, Serialize};

use super::files::Files;

pub const FILE: &str = "migration.json";
const VERSION: u32 = 1;

/// See the module docs of the move: each is written once what it says is true, `StopSent`
/// just before.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum State {
    Waiting,
    Found,
    Saved,
    Approved,
    StopSent,
    Stopped,
    Written,
    Resuming,
    Done,
    LeftAlone,
}

/// The old server: one process, by its PID, start and program together.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ServerRecord {
    pub pid: u32,
    /// Microseconds since 1970.
    pub start_time: u64,
    pub uid: u32,
    pub program: PathBuf,
    pub api: PathBuf,
    pub client: PathBuf,
}

/// A process under the old server.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProcRecord {
    pub pid: u32,
    pub start_time: u64,
}

/// What an old session is, and so how it comes back.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Kind {
    Shell,
    Agent,
    /// Its agent had quit: it doesn't come back.
    Quit,
    /// The person had ended it: it stays ended.
    Ended,
}

/// One old session.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SavedSession {
    /// The registry key.
    pub key: String,
    /// The resolved name.
    pub project: String,
    pub worktree: String,
    pub dir: PathBuf,
    pub kind: Kind,
    pub cli: Option<CliKind>,
    pub conversation: Option<String>,
}

/// An old pane that can't be reopened.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Unmatched {
    pub pane_id: String,
    pub folder: String,
    /// `shell`, or the agent's name.
    pub what: String,
}

/// What became of one session.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SessionResult {
    Waiting,
    Resumed,
    Failed(String),
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Journal {
    pub version: u32,
    pub state: State,
    pub server: Option<ServerRecord>,
    pub processes: Vec<ProcRecord>,
    pub backup: Option<String>,
    pub sessions: Vec<SavedSession>,
    pub unmatched: Vec<Unmatched>,
    /// Each new-app entry the move may change, hashed as first seen, by its name.
    pub before: BTreeMap<String, String>,
    /// By registry key and worktree, as `<key>/<worktree>`.
    pub results: BTreeMap<String, SessionResult>,
    pub reason: Option<String>,
    /// Seconds since 1970.
    pub updated_at: u64,
}

impl Journal {
    pub fn new(state: State) -> Journal {
        Journal {
            version: VERSION,
            state,
            server: None,
            processes: Vec::new(),
            backup: None,
            sessions: Vec::new(),
            unmatched: Vec::new(),
            before: BTreeMap::new(),
            results: BTreeMap::new(),
            reason: None,
            updated_at: 0,
        }
    }

    /// Whether it holds what its state needs.
    fn whole(&self) -> bool {
        match self.state {
            State::StopSent => self.server.is_some() && self.backup.is_some(),
            State::Stopped | State::Written | State::Resuming => self.backup.is_some(),
            _ => true,
        }
    }
}

/// A journal that is on disk now. Only [`JournalFile::save`] makes one.
pub struct OnDisk {
    state: State,
    server: Option<ServerRecord>,
}

impl OnDisk {
    /// Whether the stop of `server` is what was just written.
    pub fn stop_sent_to(&self, server: &ServerRecord) -> bool {
        self.state == State::StopSent && self.server.as_ref() == Some(server)
    }
}

pub struct JournalFile {
    path: PathBuf,
}

impl JournalFile {
    /// The journal of the data folder `data`.
    pub fn in_data(data: &Path) -> JournalFile {
        JournalFile {
            path: data.join(FILE),
        }
    }

    /// The journal; `None` when there is none, an error when it can't be read whole.
    pub fn load(&self, files: &dyn Files) -> Result<Option<Journal>, String> {
        let bytes = match files.read(&self.path) {
            Ok(b) => b,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(e) => return Err(format!("{}: {e}", self.path.display())),
        };
        let bad = |why: &str| format!("{} {why}", self.path.display());
        let j: Journal =
            serde_json::from_slice(&bytes).map_err(|_| bad("can't be read by this version"))?;
        if j.version != VERSION {
            return Err(bad("is from another version"));
        }
        if !j.whole() {
            return Err(bad("is incomplete"));
        }
        Ok(Some(j))
    }

    pub fn save(&self, files: &dyn Files, j: &Journal) -> Result<OnDisk, String> {
        let text = serde_json::to_vec_pretty(j).map_err(|e| e.to_string())?;
        files
            .write(&self.path, &text)
            .map_err(|e| format!("{}: {e}", self.path.display()))?;
        Ok(OnDisk {
            state: j.state,
            server: j.server.clone(),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::super::files::{testing::Failing, Disk};
    use super::*;

    fn server() -> ServerRecord {
        ServerRecord {
            pid: 42,
            start_time: 7_000_000,
            uid: 501,
            program: "/b/herdr".into(),
            api: "/x/herdr.sock".into(),
            client: "/x/herdr-client.sock".into(),
        }
    }

    fn full() -> Journal {
        let mut j = Journal::new(State::StopSent);
        j.server = Some(server());
        j.processes = vec![ProcRecord {
            pid: 43,
            start_time: 8,
        }];
        j.backup = Some("100".into());
        j.sessions = vec![SavedSession {
            key: "proj".into(),
            project: "proj".into(),
            worktree: "alpha".into(),
            dir: "/Users/x/proj/alpha".into(),
            kind: Kind::Agent,
            cli: Some(CliKind::Codex),
            conversation: Some("c-1".into()),
        }];
        j.unmatched = vec![Unmatched {
            pane_id: "w1:p1".into(),
            folder: "/Users/x".into(),
            what: "shell".into(),
        }];
        j.before.insert("flag:proj/alpha".into(), "0".into());
        j.results
            .insert("proj/alpha".into(), SessionResult::Failed("no".into()));
        j.reason = Some("why".into());
        j
    }

    #[test]
    fn a_journal_round_trips_private_and_is_replaced_whole() {
        let dir = tempfile::tempdir().unwrap();
        let file = JournalFile::in_data(dir.path());
        assert_eq!(file.load(&Disk), Ok(None));
        file.save(&Disk, &Journal::new(State::Found)).unwrap();
        let saved = file.save(&Disk, &full()).unwrap();
        assert_eq!(file.load(&Disk), Ok(Some(full())));
        assert!(saved.stop_sent_to(&server()));
        let other = ServerRecord {
            pid: 41,
            ..server()
        };
        assert!(!saved.stop_sent_to(&other));
        let names: Vec<_> = std::fs::read_dir(dir.path())
            .unwrap()
            .map(|e| e.unwrap().file_name())
            .collect();
        assert_eq!(names, [FILE]);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(dir.path().join(FILE)).unwrap();
            assert_eq!(mode.permissions().mode() & 0o777, 0o600);
        }
    }

    #[test]
    fn what_this_build_cannot_read_whole_is_refused_and_left_as_it_is() {
        let dir = tempfile::tempdir().unwrap();
        let file = JournalFile::in_data(dir.path());
        let good = serde_json::to_value(full()).unwrap();
        let with = |k: &str, v: serde_json::Value| {
            let mut j = good.clone();
            j[k] = v;
            j.to_string()
        };
        let mut unknown_inside = good.clone();
        unknown_inside["server"]["extra"] = 1.into();
        for text in [
            "not json".to_string(),
            String::new(),
            with("extra", 1.into()),
            unknown_inside.to_string(),
            with("version", 2.into()),
            with("state", "later".into()),
            with("server", serde_json::Value::Null),
            with("backup", serde_json::Value::Null),
        ] {
            std::fs::write(dir.path().join(FILE), &text).unwrap();
            assert!(file.load(&Disk).is_err(), "{text}");
            let left = std::fs::read_to_string(dir.path().join(FILE)).unwrap();
            assert_eq!(left, text);
        }
    }

    #[test]
    fn a_write_that_fails_is_told_and_keeps_the_journal_before_it() {
        let dir = tempfile::tempdir().unwrap();
        let file = JournalFile::in_data(dir.path());
        file.save(&Disk, &full()).unwrap();
        let files = Failing::at(0);
        assert!(file.save(&files, &Journal::new(State::Done)).is_err());
        assert_eq!(file.load(&Disk), Ok(Some(full())));
        assert!(file.load(&Failing::at(0)).is_err(), "an unreadable one");
        // A folder that can't take it.
        let none = JournalFile::in_data(&dir.path().join("none"));
        assert!(none.save(&Disk, &full()).is_err());
    }
}
