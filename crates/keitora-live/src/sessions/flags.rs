//! Which sessions were live and which the user terminated, kept across app runs at
//! `<home>\herdr\sessions.json`, with each live session's pane: the server outlives the app,
//! so the next run takes those panes back ([`SavedPane`]) instead of resuming them. A file
//! of the first format (no panes) reads with none. The store keeps the flags in memory and
//! writes them whole on every change; the file is read once, when the store opens.

use std::path::{Path, PathBuf};
use std::sync::Mutex;

use keitora_core::locks::lock;
use keitora_tasks::CliKind;
use serde::{Deserialize, Serialize};

/// The store's file name, in the home server's home.
pub const FILE: &str = "sessions.json";
/// What a file that couldn't be read is renamed with (plus the time).
const BROKEN: &str = "broken";
/// The format written: 2 records each live session's pane.
const VERSION: u32 = 2;

/// One session's flags.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Flag {
    /// It ran when last seen (resumed at the next start unless terminated).
    pub live: bool,
    /// The user ended it; it stays down until launched again.
    pub terminated: bool,
}

/// The pane a live session ran in, as its launch left it: what a later run of the app needs
/// to take it back from a server that outlived the app.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SavedPane {
    pub pane_id: String,
    pub terminal_id: String,
    /// The binding's generation: a pane taken back keeps it.
    pub generation: u64,
    /// See [`super::Binding::unsendable`].
    #[serde(default)]
    pub unsendable: bool,
    /// See [`super::Binding::via_shim`].
    #[serde(default)]
    pub via_shim: bool,
}

/// How a session brought over from the old app comes back. One without a saved launch comes
/// back as any other session does.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SavedLaunch {
    /// A plain shell.
    Shell,
    /// `cli` in exactly this conversation; never a new one.
    Agent { cli: CliKind, session_id: String },
    /// `cli`, whose conversation isn't known: the person is asked.
    Ask { cli: CliKind },
}

/// One session, keyed by registry key and worktree.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct FlagEntry {
    pub key: String,
    pub worktree: String,
    pub flag: Flag,
    /// The pane it runs in while live; `None` in a first-format file, and once it isn't.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pane: Option<SavedPane>,
    /// How it comes back, until it once has.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub launch: Option<SavedLaunch>,
}

/// Every session's flags.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SessionFlags {
    pub version: u32,
    pub entries: Vec<FlagEntry>,
}

impl SessionFlags {
    /// The flags of `key`/`wt` (none set when it has no entry).
    pub fn get(&self, key: &str, wt: &str) -> Flag {
        self.entry(key, wt).map(|e| e.flag).unwrap_or_default()
    }

    /// Whether `key`/`wt` has an entry: this backend launched it at some point.
    pub fn knows(&self, key: &str, wt: &str) -> bool {
        self.entry(key, wt).is_some()
    }

    fn entry(&self, key: &str, wt: &str) -> Option<&FlagEntry> {
        self.entries
            .iter()
            .find(|e| e.key == key && e.worktree == wt)
    }

    /// Set the flags of `key`/`wt`. A session no longer live has no pane, and one the user
    /// ended no saved launch.
    pub fn set(&mut self, key: &str, wt: &str, flag: Flag) {
        let e = self.entry_mut(key, wt);
        e.flag = flag;
        if !flag.live {
            e.pane = None;
        }
        if flag.terminated {
            e.launch = None;
        }
    }

    /// How `key`/`wt` comes back (`None`: as any session does).
    pub fn set_launch(&mut self, key: &str, wt: &str, launch: Option<SavedLaunch>) {
        self.entry_mut(key, wt).launch = launch;
    }

    /// See [`SessionFlags::set_launch`].
    pub fn launch(&self, key: &str, wt: &str) -> Option<&SavedLaunch> {
        self.entry(key, wt).and_then(|e| e.launch.as_ref())
    }

    /// Record the pane `key`/`wt` runs in (`None`: none to take back).
    pub fn set_pane(&mut self, key: &str, wt: &str, pane: Option<SavedPane>) {
        self.entry_mut(key, wt).pane = pane;
    }

    /// The pane `key`/`wt` was last recorded running in.
    pub fn pane(&self, key: &str, wt: &str) -> Option<&SavedPane> {
        self.entry(key, wt).and_then(|e| e.pane.as_ref())
    }

    /// Forget every recorded pane (a server that started anew has none of them).
    pub fn clear_panes(&mut self) {
        for e in &mut self.entries {
            e.pane = None;
        }
    }

    fn entry_mut(&mut self, key: &str, wt: &str) -> &mut FlagEntry {
        let at = match self
            .entries
            .iter()
            .position(|e| e.key == key && e.worktree == wt)
        {
            Some(at) => at,
            None => {
                self.entries.push(FlagEntry {
                    key: key.to_string(),
                    worktree: wt.to_string(),
                    flag: Flag::default(),
                    pane: None,
                    launch: None,
                });
                self.entries.len() - 1
            }
        };
        &mut self.entries[at]
    }

    /// The live, unterminated sessions with a recorded pane, as `(key, worktree, pane)`:
    /// what a run that adopted the server takes back.
    pub fn to_adopt(&self) -> Vec<(String, String, SavedPane)> {
        self.entries
            .iter()
            .filter(|e| e.flag.live && !e.flag.terminated)
            .filter_map(|e| Some((e.key.clone(), e.worktree.clone(), e.pane.clone()?)))
            .collect()
    }

    /// The sessions a new server relaunches: live and not terminated.
    pub fn to_resume(&self) -> Vec<(String, String)> {
        self.entries
            .iter()
            .filter(|e| e.flag.live && !e.flag.terminated)
            .map(|e| (e.key.clone(), e.worktree.clone()))
            .collect()
    }
}

/// The flag file, and the flags in memory. It only ever writes its own explicit path (and,
/// once, moves a broken one aside next to it).
#[derive(Debug)]
pub struct FlagStore {
    path: PathBuf,
    flags: Mutex<SessionFlags>,
}

impl FlagStore {
    /// The store in the home server's home, with the flags the file holds. A file that
    /// can't be read or parsed is moved aside (to `sessions.json.broken-<secs>` in the same
    /// folder) and the store starts empty: a bad file never fails an action. The second
    /// value says what happened to a bad file.
    pub fn open(herdr_home: &Path) -> (FlagStore, Option<String>) {
        let path = herdr_home.join(FILE);
        let (flags, note) = match read(&path) {
            Ok(flags) => (flags, None),
            Err(e) => {
                let aside = herdr_home.join(format!("{FILE}.{BROKEN}-{}", now_secs()));
                let moved = match std::fs::rename(&path, &aside) {
                    Ok(()) => format!("moved it to {}", aside.display()),
                    Err(m) => format!("could not move it aside ({m})"),
                };
                (
                    empty(),
                    Some(format!("{e}; starting with no flags, {moved}")),
                )
            }
        };
        let store = FlagStore {
            path,
            flags: Mutex::new(flags),
        };
        (store, note)
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    /// The flags in the file now (a fresh read; `open` is what the store runs on).
    pub fn load(&self) -> Result<SessionFlags, String> {
        read(&self.path)
    }

    /// The flags in the file under `herdr_home`, read only: nothing is moved or written
    /// (a check from outside the backend, such as a scripted run's).
    pub fn read_at(herdr_home: &Path) -> Result<SessionFlags, String> {
        read(&herdr_home.join(FILE))
    }

    /// The flags in memory.
    pub fn flags(&self) -> SessionFlags {
        lock(&self.flags).clone()
    }

    /// The flags of `key`/`wt`.
    pub fn get(&self, key: &str, wt: &str) -> Flag {
        lock(&self.flags).get(key, wt)
    }

    /// Change the flags and write them all (`write_atomic`: a temp file, then a rename).
    /// The change is kept only once it is written; the file is never read back.
    pub fn update(&self, f: impl FnOnce(&mut SessionFlags)) -> Result<SessionFlags, String> {
        let mut flags = lock(&self.flags);
        let mut next = flags.clone();
        f(&mut next);
        next.version = VERSION;
        let text = serde_json::to_string_pretty(&next).map_err(|e| e.to_string())?;
        let write = || -> std::io::Result<()> {
            if let Some(dir) = self.path.parent() {
                std::fs::create_dir_all(dir)?;
            }
            keitora_tasks::write_atomic(&self.path, text.as_bytes())
        };
        write().map_err(|e| format!("writing {}: {e}", self.path.display()))?;
        *flags = next.clone();
        Ok(next)
    }
}

fn empty() -> SessionFlags {
    SessionFlags {
        version: VERSION,
        entries: Vec::new(),
    }
}

fn now_secs() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

/// The flags at `path`; none when the file doesn't exist yet.
fn read(path: &Path) -> Result<SessionFlags, String> {
    match std::fs::read_to_string(path) {
        Ok(text) => {
            serde_json::from_str(&text).map_err(|e| format!("reading {}: {e}", path.display()))
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(empty()),
        Err(e) => Err(format!("reading {}: {e}", path.display())),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn flags_round_trip_through_their_own_file_only() {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path().join("herdr");
        let (store, note) = FlagStore::open(&home);
        assert_eq!(note, None, "no file is not a broken one");
        assert_eq!(store.path(), home.join("sessions.json"));
        assert!(store.flags().entries.is_empty());
        let live = Flag {
            live: true,
            terminated: false,
        };
        store.update(|f| f.set("proj", "alpha", live)).unwrap();
        store
            .update(|f| {
                f.set(
                    "proj",
                    "bravo",
                    Flag {
                        live: false,
                        terminated: true,
                    },
                )
            })
            .unwrap();
        let back = store.load().unwrap();
        assert_eq!(back, store.flags(), "memory and file agree");
        assert_eq!(back.get("proj", "alpha"), live);
        assert!(back.get("proj", "bravo").terminated);
        assert_eq!(back.get("proj", "charlie"), Flag::default());
        assert!(!back.knows("proj", "charlie"));
        assert_eq!(back.to_resume(), vec![("proj".into(), "alpha".into())]);
        assert_eq!(FlagStore::read_at(&home).unwrap(), back);
        // A second store reads what the first wrote.
        let (again, _) = FlagStore::open(&home);
        assert_eq!(again.get("proj", "alpha"), live);
        // Only the store's own file is left behind.
        let names: Vec<String> = std::fs::read_dir(&home)
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        assert_eq!(names, vec!["sessions.json".to_string()]);
    }

    fn saved(pane: &str, generation: u64) -> SavedPane {
        SavedPane {
            pane_id: pane.into(),
            terminal_id: format!("t-{pane}"),
            generation,
            unsendable: false,
            via_shim: true,
        }
    }

    #[test]
    fn a_live_session_keeps_its_pane_until_it_is_no_longer_live() {
        let dir = tempfile::tempdir().unwrap();
        let (store, _) = FlagStore::open(dir.path());
        let live = Flag {
            live: true,
            terminated: false,
        };
        store
            .update(|f| {
                f.set("proj", "alpha", live);
                f.set_pane("proj", "alpha", Some(saved("p1", 3)));
                f.set("proj", "bravo", live);
                f.set_pane("proj", "bravo", Some(saved("p2", 1)));
            })
            .unwrap();
        let back = store.load().unwrap();
        assert_eq!(back.version, 2);
        assert_eq!(back.pane("proj", "alpha"), Some(&saved("p1", 3)));
        assert_eq!(back.to_adopt().len(), 2);
        // A relaunch's flag write keeps the pane; a quit drops it.
        store
            .update(|f| {
                f.set("proj", "alpha", live);
                f.set("proj", "bravo", Flag::default());
            })
            .unwrap();
        let back = store.load().unwrap();
        assert_eq!(back.pane("proj", "alpha"), Some(&saved("p1", 3)));
        assert_eq!(back.pane("proj", "bravo"), None);
        assert_eq!(
            back.to_adopt(),
            vec![("proj".into(), "alpha".into(), saved("p1", 3))]
        );
        store.update(SessionFlags::clear_panes).unwrap();
        assert!(store.load().unwrap().to_adopt().is_empty());
        assert!(
            store.load().unwrap().get("proj", "alpha").live,
            "flags stay"
        );
    }

    #[test]
    fn v1_flags_load_without_panes() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(
            dir.path().join(FILE),
            r#"{"version":1,"entries":[
                {"key":"proj","worktree":"alpha","flag":{"live":true,"terminated":false}},
                {"key":"proj","worktree":"bravo","flag":{"live":false,"terminated":true}}]}"#,
        )
        .unwrap();
        let (store, note) = FlagStore::open(dir.path());
        assert_eq!(note, None, "a first-format file is no broken one");
        let flags = store.flags();
        assert!(flags.get("proj", "alpha").live);
        assert!(flags.get("proj", "bravo").terminated);
        assert_eq!(flags.pane("proj", "alpha"), None);
        assert!(flags.to_adopt().is_empty());
        assert_eq!(flags.to_resume(), vec![("proj".into(), "alpha".into())]);
        // The next write is the new format, its entries as they were.
        store
            .update(|f| f.set_pane("proj", "alpha", Some(saved("p7", 2))))
            .unwrap();
        let text = std::fs::read_to_string(dir.path().join(FILE)).unwrap();
        assert!(text.contains("\"version\": 2"), "{text}");
        assert_eq!(
            text.matches("\"pane\"").count(),
            1,
            "only the live one has a pane: {text}"
        );
        assert_eq!(
            store.load().unwrap().pane("proj", "alpha"),
            Some(&saved("p7", 2))
        );
    }

    /// Entries without a saved launch are written byte for byte as before it existed.
    #[test]
    fn an_entry_without_a_saved_launch_keeps_its_bytes() {
        let dir = tempfile::tempdir().unwrap();
        let entries = r#"  "entries": [
    {
      "key": "proj",
      "worktree": "alpha",
      "flag": {
        "live": true,
        "terminated": false
      },
      "pane": {
        "pane_id": "p1",
        "terminal_id": "t1",
        "generation": 3,
        "unsendable": false,
        "via_shim": false
      }
    },
    {
      "key": "proj",
      "worktree": "bravo",
      "flag": {
        "live": false,
        "terminated": true
      }
    }
  ]
}"#;
        for version in [1, 2] {
            let text = |v: u32| format!("{{\n  \"version\": {v},\n{entries}");
            std::fs::write(dir.path().join(FILE), text(version)).unwrap();
            let (store, note) = FlagStore::open(dir.path());
            assert_eq!(note, None);
            store.update(|_| {}).unwrap();
            let back = std::fs::read_to_string(store.path()).unwrap();
            assert_eq!(back, text(2));
        }
    }

    #[test]
    fn a_saved_launch_round_trips_and_goes_when_the_user_ends_the_session() {
        let dir = tempfile::tempdir().unwrap();
        let (store, _) = FlagStore::open(dir.path());
        let all = [
            SavedLaunch::Shell,
            SavedLaunch::Agent {
                cli: CliKind::Codex,
                session_id: "c-1".into(),
            },
            SavedLaunch::Ask {
                cli: CliKind::Claude,
            },
        ];
        for (i, l) in all.iter().enumerate() {
            let wt = format!("w{i}");
            store
                .update(|f| f.set_launch("proj", &wt, Some(l.clone())))
                .unwrap();
        }
        let back = store.load().unwrap();
        for (i, l) in all.iter().enumerate() {
            assert_eq!(back.launch("proj", &format!("w{i}")), Some(l));
        }
        let ended = Flag {
            live: false,
            terminated: true,
        };
        store.update(|f| f.set("proj", "w0", ended)).unwrap();
        let quit = Flag::default();
        store.update(|f| f.set("proj", "w1", quit)).unwrap();
        let back = store.load().unwrap();
        assert_eq!(back.launch("proj", "w0"), None);
        assert_eq!(back.launch("proj", "w1"), Some(&all[1]));
    }

    #[test]
    fn a_broken_file_is_moved_aside_and_the_store_starts_fresh() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join(FILE);
        std::fs::write(&file, "not json").unwrap();
        let (store, note) = FlagStore::open(dir.path());
        let note = note.unwrap();
        assert!(note.contains("moved it to"), "{note}");
        assert!(store.flags().entries.is_empty());
        assert!(!file.exists(), "the broken file is out of the way");
        let aside: Vec<String> = std::fs::read_dir(dir.path())
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        assert_eq!(aside.len(), 1, "{aside:?}");
        assert!(aside[0].starts_with("sessions.json.broken-"), "{aside:?}");
        assert_eq!(
            std::fs::read_to_string(dir.path().join(&aside[0])).unwrap(),
            "not json"
        );
        // Every write works from here on, and the file reads back.
        store
            .update(|f| f.set("proj", "alpha", Flag::default()))
            .unwrap();
        assert!(store.load().unwrap().knows("proj", "alpha"));
    }

    #[test]
    fn a_file_broken_later_never_fails_a_write() {
        let dir = tempfile::tempdir().unwrap();
        let (store, _) = FlagStore::open(dir.path());
        store
            .update(|f| f.set("proj", "alpha", Flag::default()))
            .unwrap();
        // Someone garbles the file: the store never reads it back, and overwrites it.
        std::fs::write(store.path(), "{garbled").unwrap();
        store
            .update(|f| f.set("proj", "bravo", Flag::default()))
            .unwrap();
        let back = store.load().unwrap();
        assert!(back.knows("proj", "alpha") && back.knows("proj", "bravo"));
    }

    #[test]
    fn a_failed_write_keeps_the_flags_as_they_were() {
        let dir = tempfile::tempdir().unwrap();
        // The store's folder is a file: nothing can be written under it.
        let home = dir.path().join("herdr");
        std::fs::write(&home, "a file").unwrap();
        let (store, _) = FlagStore::open(&home);
        assert!(store
            .update(|f| f.set("proj", "alpha", Flag::default()))
            .is_err());
        assert!(!store.flags().knows("proj", "alpha"));
    }
}
