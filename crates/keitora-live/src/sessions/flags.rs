//! Which sessions were live and which the user terminated, kept across app runs at
//! `<home>\herdr\sessions.json`, with each live session's pane: the server outlives the app,
//! so the next run takes those panes back ([`SavedPane`]) instead of resuming them. A file
//! of the first format (no panes) reads with none. The store keeps the flags in memory and
//! writes them whole on every change; the file is read once, when the store opens.
//!
//! Beside the flags, in memory only, each lane a launch has read has an intent epoch
//! ([`Epoch`]): an action that stops the lane (terminate, stop all, release, quit, shutdown)
//! bumps it inside its own flag write, and a launch commits through
//! [`FlagStore::update_checked`], which writes nothing once the lane was bumped since the
//! launch read it.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, AtomicU8, Ordering};
use std::sync::{Arc, Mutex};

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

/// Why a lane's intent epoch moved: the action that wanted the lane stopped.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub(crate) enum Why {
    Terminate = 1,
    StopAll = 2,
    Release = 3,
    Quit = 4,
    Shutdown = 5,
}

impl Why {
    /// The action in the past tense, as a user-facing message puts it ("@wt was {text}").
    pub(crate) fn text(self) -> &'static str {
        match self {
            Why::Terminate => "terminated",
            Why::StopAll => "stopped",
            Why::Release => "released",
            Why::Quit => "quit",
            Why::Shutdown => "shut down",
        }
    }

    fn from_u8(v: u8) -> Why {
        match v {
            2 => Why::StopAll,
            3 => Why::Release,
            4 => Why::Quit,
            5 => Why::Shutdown,
            // A bump stores its reason before it moves the epoch, so a moved epoch always
            // has one; 1 is the only other value written.
            _ => Why::Terminate,
        }
    }
}

impl std::fmt::Display for Why {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.text())
    }
}

/// Why a launch stopped before its commit: an action bumped the lane, or the resume run it
/// belonged to is over (its generation moved).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Stop {
    Actor(Why),
    Generation,
}

/// What [`FlagStore::update_checked`] did.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Checked {
    /// The write was applied and the file written; `after` ran under the flag lock.
    Written,
    /// Nothing was written and `after` did not run.
    Stale(Stop),
}

/// One lane's intent: how many times an action wanted it stopped, and the latest reason.
/// Never written to disk.
#[derive(Debug, Default)]
struct LaneIntent {
    epoch: AtomicU64,
    why: AtomicU8,
}

impl LaneIntent {
    /// The reason first, then the epoch: whoever sees the epoch move sees the reason.
    fn bump(&self, why: Why) {
        self.why.store(why as u8, Ordering::SeqCst);
        self.epoch.fetch_add(1, Ordering::SeqCst);
    }
}

/// A lane's intent epoch as a launch read it.
#[derive(Clone, Debug)]
pub(crate) struct Epoch {
    cell: Arc<LaneIntent>,
    seen: u64,
}

impl Epoch {
    /// The action that bumped this lane since it was read, if any: one atomic load, no
    /// lock. The commit checks again under the flag lock.
    pub(crate) fn stale(&self) -> Option<Why> {
        if self.cell.epoch.load(Ordering::SeqCst) == self.seen {
            None
        } else {
            Some(Why::from_u8(self.cell.why.load(Ordering::SeqCst)))
        }
    }
}

/// One lane's flag, saved launch and intent epoch, read in one hold of the flag lock.
#[derive(Clone, Debug)]
pub(crate) struct LaneRead {
    pub flag: Flag,
    pub launch: Option<SavedLaunch>,
    pub epoch: Epoch,
}

/// The lanes an action stops ([`FlagStore::stop_lanes`]).
#[derive(Clone, Copy, Debug)]
pub(crate) enum Lanes<'a> {
    /// One lane: its registry key and worktree.
    One(&'a str, &'a str),
    /// Every lane of the project registered as this key.
    Project(&'a str),
    /// Every lane.
    All,
}

/// Bump the intents of `which` lanes. Only lanes that have an intent entry are bumped: a
/// lane with none was never read by a launch, so no launch of it is in flight.
fn bump(lanes: &HashMap<(String, String), Arc<LaneIntent>>, which: Lanes, why: Why) {
    match which {
        Lanes::One(key, wt) => {
            if let Some(cell) = lanes.get(&(key.to_string(), wt.to_string())) {
                cell.bump(why);
            }
        }
        Lanes::Project(key) => lanes
            .iter()
            .filter(|((k, _), _)| k == key)
            .for_each(|(_, cell)| cell.bump(why)),
        Lanes::All => lanes.values().for_each(|cell| cell.bump(why)),
    }
}

/// What the flag lock guards: the flags, and the lane intents beside them.
#[derive(Debug)]
struct FlagsInner {
    flags: SessionFlags,
    lanes: HashMap<(String, String), Arc<LaneIntent>>,
}

/// The flag file, and the flags in memory. It only ever writes its own explicit path (and,
/// once, moves a broken one aside next to it).
#[derive(Debug)]
pub struct FlagStore {
    path: PathBuf,
    inner: Mutex<FlagsInner>,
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
            inner: Mutex::new(FlagsInner {
                flags,
                lanes: HashMap::new(),
            }),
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
        lock(&self.inner).flags.clone()
    }

    /// The flags of `key`/`wt`.
    pub fn get(&self, key: &str, wt: &str) -> Flag {
        lock(&self.inner).flags.get(key, wt)
    }

    /// Under the flag lock: the lane's flag, saved launch and intent epoch (creating the
    /// lane's intent entry at 0 if it has none).
    pub(crate) fn read_lane(&self, key: &str, wt: &str) -> LaneRead {
        let mut inner = lock(&self.inner);
        let flag = inner.flags.get(key, wt);
        let launch = inner.flags.launch(key, wt).cloned();
        let cell = inner
            .lanes
            .entry((key.to_string(), wt.to_string()))
            .or_default()
            .clone();
        let seen = cell.epoch.load(Ordering::SeqCst);
        LaneRead {
            flag,
            launch,
            epoch: Epoch { cell, seen },
        }
    }

    /// Change the flags and write them all (`write_atomic`: a temp file, then a rename).
    /// The change is kept only once it is written; the file is never read back.
    pub fn update(&self, f: impl FnOnce(&mut SessionFlags)) -> Result<(), String> {
        self.apply(&mut lock(&self.inner), f)
    }

    /// An action that stops lanes (`which`, for `why`): their intents are bumped, then
    /// `edit` is applied and written as by [`FlagStore::update`], all in one hold of the flag
    /// lock, so a launch of one of them in flight goes stale. The bump stands even if the
    /// write fails.
    pub(crate) fn stop_lanes(
        &self,
        which: Lanes,
        why: Why,
        edit: impl FnOnce(&mut SessionFlags),
    ) -> Result<(), String> {
        let mut inner = lock(&self.inner);
        bump(&inner.lanes, which, why);
        self.apply(&mut inner, edit)
    }

    /// Bump every lane intent without a file write (shutdown: the flags stay for the next
    /// start).
    pub(crate) fn bump_all(&self, why: Why) {
        bump(&lock(&self.inner).lanes, Lanes::All, why);
    }

    /// A launch's checked write. Under the flag lock, the lane must not have been bumped
    /// since `epoch` was read and `still()` must hold; then `write` is applied, the file is
    /// written, and `after` runs, still under the flag lock (it may take the map lock: the
    /// lock order is flags, then map). Otherwise nothing is written, nothing runs, and the
    /// reason comes back. A failed file write is an `Err`, with `after` not run.
    pub(crate) fn update_checked(
        &self,
        epoch: &Epoch,
        still: impl FnOnce() -> bool,
        write: impl FnOnce(&mut SessionFlags),
        after: impl FnOnce(),
    ) -> Result<Checked, String> {
        let mut inner = lock(&self.inner);
        if let Some(why) = epoch.stale() {
            return Ok(Checked::Stale(Stop::Actor(why)));
        }
        if !still() {
            return Ok(Checked::Stale(Stop::Generation));
        }
        self.apply(&mut inner, write)?;
        after();
        Ok(Checked::Written)
    }

    /// The one write path, under the flag lock (`inner`): apply `f` to a copy of the flags,
    /// write the copy to the file and, once written, keep it in memory.
    fn apply(
        &self,
        inner: &mut FlagsInner,
        f: impl FnOnce(&mut SessionFlags),
    ) -> Result<(), String> {
        let mut next = inner.flags.clone();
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
        inner.flags = next;
        Ok(())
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

    fn live() -> Flag {
        Flag {
            live: true,
            terminated: false,
        }
    }

    fn has_lane(store: &FlagStore, key: &str, wt: &str) -> bool {
        lock(&store.inner)
            .lanes
            .contains_key(&(key.to_string(), wt.to_string()))
    }

    #[test]
    fn why_reads_in_the_past_tense() {
        let all = [
            (Why::Terminate, "terminated"),
            (Why::StopAll, "stopped"),
            (Why::Release, "released"),
            (Why::Quit, "quit"),
            (Why::Shutdown, "shut down"),
        ];
        for (why, text) in all {
            assert_eq!(why.text(), text);
            assert_eq!(why.to_string(), text);
            assert_eq!(Why::from_u8(why as u8), why);
        }
    }

    #[test]
    fn read_lane_returns_the_flag_and_launch_and_a_fresh_epoch() {
        let dir = tempfile::tempdir().unwrap();
        let (store, _) = FlagStore::open(dir.path());
        store
            .update(|f| {
                f.set("proj", "alpha", live());
                f.set_launch("proj", "alpha", Some(SavedLaunch::Shell));
            })
            .unwrap();
        assert!(!has_lane(&store, "proj", "alpha"), "no entry until read");
        let first = store.read_lane("proj", "alpha");
        assert_eq!(first.flag, live());
        assert_eq!(first.launch, Some(SavedLaunch::Shell));
        assert_eq!(first.epoch.seen, 0);
        assert_eq!(first.epoch.stale(), None);
        let again = store.read_lane("proj", "alpha");
        assert!(
            Arc::ptr_eq(&first.epoch.cell, &again.epoch.cell),
            "same cell"
        );
        assert_eq!(again.epoch.seen, 0);
        // A lane with no flags reads as none set, and still gets an epoch.
        let unknown = store.read_lane("proj", "bravo");
        assert_eq!(unknown.flag, Flag::default());
        assert_eq!(unknown.launch, None);
        assert_eq!(unknown.epoch.stale(), None);
    }

    #[test]
    fn epochs_are_never_written_to_the_file() {
        let dir = tempfile::tempdir().unwrap();
        let (store, _) = FlagStore::open(dir.path());
        store.update(|f| f.set("proj", "alpha", live())).unwrap();
        let before = std::fs::read_to_string(store.path()).unwrap();
        store.read_lane("proj", "alpha");
        store
            .stop_lanes(Lanes::One("proj", "alpha"), Why::Release, |_| {})
            .unwrap();
        let after = std::fs::read_to_string(store.path()).unwrap();
        assert_eq!(after, before, "a bump changes no byte of the file");
        assert!(
            !after.contains("epoch") && !after.contains("why"),
            "{after}"
        );
        // A new store over the same file starts every lane at 0.
        let (again, _) = FlagStore::open(dir.path());
        let read = again.read_lane("proj", "alpha");
        assert_eq!(read.epoch.seen, 0);
        assert_eq!(read.flag, live());
    }

    #[test]
    fn a_stop_makes_an_earlier_read_stale() {
        let dir = tempfile::tempdir().unwrap();
        let (store, _) = FlagStore::open(dir.path());
        let before = store.read_lane("proj", "alpha");
        store
            .stop_lanes(Lanes::One("proj", "alpha"), Why::Terminate, |f| {
                f.set(
                    "proj",
                    "alpha",
                    Flag {
                        live: false,
                        terminated: true,
                    },
                );
            })
            .unwrap();
        assert_eq!(before.epoch.stale(), Some(Why::Terminate));
        let after = store.read_lane("proj", "alpha");
        assert!(after.flag.terminated, "the bump's write landed with it");
        assert_eq!(after.epoch.seen, 1);
        assert_eq!(after.epoch.stale(), None, "read after the bump");
        store
            .stop_lanes(Lanes::One("proj", "alpha"), Why::Release, |_| {})
            .unwrap();
        assert_eq!(
            before.epoch.stale(),
            Some(Why::Release),
            "the latest reason"
        );
        assert_eq!(after.epoch.stale(), Some(Why::Release));
        // update ignores the intents.
        store.update(|f| f.set("proj", "alpha", live())).unwrap();
        assert_eq!(store.read_lane("proj", "alpha").epoch.seen, 2);
    }

    #[test]
    fn project_and_all_bumps_touch_only_lanes_with_an_entry() {
        let dir = tempfile::tempdir().unwrap();
        let (store, _) = FlagStore::open(dir.path());
        let alpha = store.read_lane("proj", "alpha");
        let bravo = store.read_lane("proj", "bravo");
        let other = store.read_lane("other-proj", "alpha");
        store
            .stop_lanes(Lanes::One("proj", "charlie"), Why::Terminate, |_| {})
            .unwrap();
        store
            .stop_lanes(Lanes::Project("proj"), Why::Release, |_| {})
            .unwrap();
        assert_eq!(alpha.epoch.stale(), Some(Why::Release));
        assert_eq!(bravo.epoch.stale(), Some(Why::Release));
        assert_eq!(other.epoch.stale(), None, "another project is untouched");
        assert!(!has_lane(&store, "proj", "charlie"), "no entry is made");
        store.stop_lanes(Lanes::All, Why::StopAll, |_| {}).unwrap();
        assert_eq!(alpha.epoch.stale(), Some(Why::StopAll));
        assert_eq!(other.epoch.stale(), Some(Why::StopAll));
        assert!(!has_lane(&store, "proj", "charlie"));
        let charlie = store.read_lane("proj", "charlie");
        assert_eq!(charlie.epoch.seen, 0, "a lane never bumped starts at 0");
        assert_eq!(store.read_lane("proj", "alpha").epoch.seen, 2);
    }

    #[test]
    fn the_store_bump_all_writes_nothing() {
        let dir = tempfile::tempdir().unwrap();
        let (store, _) = FlagStore::open(dir.path());
        store.update(|f| f.set("proj", "alpha", live())).unwrap();
        let alpha = store.read_lane("proj", "alpha");
        let bravo = store.read_lane("proj", "bravo");
        let meta = std::fs::metadata(store.path()).unwrap();
        let text = std::fs::read_to_string(store.path()).unwrap();
        let flags = store.flags();
        store.bump_all(Why::Shutdown);
        assert_eq!(alpha.epoch.stale(), Some(Why::Shutdown));
        assert_eq!(bravo.epoch.stale(), Some(Why::Shutdown));
        let now = std::fs::metadata(store.path()).unwrap();
        assert_eq!(now.modified().unwrap(), meta.modified().unwrap());
        assert_eq!(std::fs::read_to_string(store.path()).unwrap(), text);
        assert_eq!(store.flags(), flags, "the flags stay for the next start");
    }

    #[test]
    fn a_bump_stands_when_the_write_fails() {
        let dir = tempfile::tempdir().unwrap();
        // The store's folder is a file: nothing can be written under it.
        let home = dir.path().join("herdr");
        std::fs::write(&home, "a file").unwrap();
        let (store, _) = FlagStore::open(&home);
        let read = store.read_lane("proj", "alpha");
        let wrote = store.stop_lanes(Lanes::One("proj", "alpha"), Why::Terminate, |f| {
            f.set(
                "proj",
                "alpha",
                Flag {
                    live: false,
                    terminated: true,
                },
            );
        });
        assert!(wrote.is_err());
        assert_eq!(read.epoch.stale(), Some(Why::Terminate), "the bump stands");
        assert!(!store.flags().knows("proj", "alpha"), "the write does not");
    }

    #[test]
    fn a_checked_write_lands_and_runs_after_under_the_flag_lock() {
        use std::sync::atomic::AtomicBool;
        let dir = tempfile::tempdir().unwrap();
        let (store, _) = FlagStore::open(dir.path());
        let store = Arc::new(store);
        let read = store.read_lane("proj", "alpha");
        let after_done = Arc::new(AtomicBool::new(false));
        let mut reader = None;
        let got = store
            .update_checked(
                &read.epoch,
                || true,
                |f| {
                    f.set("proj", "alpha", live());
                    f.set_pane("proj", "alpha", Some(saved("p1", 4)));
                },
                || {
                    assert!(store.inner.try_lock().is_err(), "the flag lock is held");
                    // Another thread's read waits until `after` has returned.
                    let (store, done) = (Arc::clone(&store), Arc::clone(&after_done));
                    reader = Some(std::thread::spawn(move || {
                        let flags = store.flags();
                        (done.load(Ordering::SeqCst), flags)
                    }));
                    after_done.store(true, Ordering::SeqCst);
                },
            )
            .unwrap();
        assert_eq!(got, Checked::Written);
        let (saw_done, flags) = reader.unwrap().join().unwrap();
        assert!(saw_done, "the concurrent read blocked until after returned");
        assert!(flags.get("proj", "alpha").live);
        let file = store.load().unwrap();
        assert!(file.get("proj", "alpha").live, "the file is written");
        assert_eq!(file.pane("proj", "alpha"), Some(&saved("p1", 4)));
    }

    #[test]
    fn a_stale_epoch_writes_nothing_and_runs_nothing() {
        let dir = tempfile::tempdir().unwrap();
        let (store, _) = FlagStore::open(dir.path());
        store.update(|f| f.set("proj", "alpha", live())).unwrap();
        let read = store.read_lane("proj", "alpha");
        store
            .stop_lanes(Lanes::One("proj", "alpha"), Why::Terminate, |f| {
                f.set(
                    "proj",
                    "alpha",
                    Flag {
                        live: false,
                        terminated: true,
                    },
                );
            })
            .unwrap();
        let text = std::fs::read_to_string(store.path()).unwrap();
        let (mut still, mut wrote, mut after) = (false, false, false);
        let got = store
            .update_checked(
                &read.epoch,
                || {
                    still = true;
                    true
                },
                |f| {
                    wrote = true;
                    f.set("proj", "alpha", live());
                },
                || after = true,
            )
            .unwrap();
        assert_eq!(got, Checked::Stale(Stop::Actor(Why::Terminate)));
        assert!(
            !still && !wrote && !after,
            "nothing runs past the epoch check"
        );
        assert_eq!(std::fs::read_to_string(store.path()).unwrap(), text);
        assert!(store.get("proj", "alpha").terminated);
    }

    #[test]
    fn a_moved_generation_writes_nothing_and_runs_nothing() {
        let dir = tempfile::tempdir().unwrap();
        let (store, _) = FlagStore::open(dir.path());
        let read = store.read_lane("proj", "alpha");
        let (mut wrote, mut after) = (false, false);
        let got = store
            .update_checked(
                &read.epoch,
                || false,
                |f| {
                    wrote = true;
                    f.set("proj", "alpha", live());
                },
                || after = true,
            )
            .unwrap();
        assert_eq!(got, Checked::Stale(Stop::Generation));
        assert!(!wrote && !after);
        assert!(!store.flags().knows("proj", "alpha"));
        assert!(!store.path().exists(), "no file was written");
    }

    #[test]
    fn a_checked_write_that_fails_to_write_runs_no_after() {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path().join("herdr");
        std::fs::write(&home, "a file").unwrap();
        let (store, _) = FlagStore::open(&home);
        let read = store.read_lane("proj", "alpha");
        let mut after = false;
        let got = store.update_checked(
            &read.epoch,
            || true,
            |f| f.set("proj", "alpha", live()),
            || after = true,
        );
        assert!(got.is_err());
        assert!(!after);
        assert!(!store.flags().knows("proj", "alpha"));
    }

    fn terminate(store: &FlagStore) {
        store
            .stop_lanes(Lanes::One("proj", "alpha"), Why::Terminate, |f| {
                f.set(
                    "proj",
                    "alpha",
                    Flag {
                        live: false,
                        terminated: true,
                    },
                );
            })
            .unwrap();
    }

    fn commit(store: &FlagStore, epoch: &Epoch, write: impl FnOnce()) -> Checked {
        store
            .update_checked(
                epoch,
                || true,
                |f| {
                    write();
                    f.set("proj", "alpha", live());
                    f.set_pane("proj", "alpha", Some(saved("p1", 1)));
                },
                || {},
            )
            .unwrap()
    }

    /// An actor already inside its write when a commit arrives: the commit sees its bump.
    #[test]
    fn an_actor_inside_its_write_makes_a_racing_commit_stale() {
        use std::sync::mpsc::channel;
        let dir = tempfile::tempdir().unwrap();
        let (store, _) = FlagStore::open(dir.path());
        let store = Arc::new(store);
        store.update(|f| f.set("proj", "alpha", live())).unwrap();
        let read = store.read_lane("proj", "alpha");
        let (entered_tx, entered) = channel();
        let (release, release_rx) = channel::<()>();
        let actor = {
            let store = Arc::clone(&store);
            std::thread::spawn(move || {
                store
                    .stop_lanes(Lanes::One("proj", "alpha"), Why::Terminate, |f| {
                        entered_tx.send(()).unwrap();
                        release_rx.recv().unwrap();
                        f.set(
                            "proj",
                            "alpha",
                            Flag {
                                live: false,
                                terminated: true,
                            },
                        );
                    })
                    .unwrap();
            })
        };
        entered.recv().unwrap();
        let committer = {
            let store = Arc::clone(&store);
            std::thread::spawn(move || commit(&store, &read.epoch, || {}))
        };
        release.send(()).unwrap();
        actor.join().unwrap();
        let got = committer.join().unwrap();
        assert_eq!(got, Checked::Stale(Stop::Actor(Why::Terminate)));
        let file = store.load().unwrap();
        assert_eq!(
            file.get("proj", "alpha"),
            Flag {
                live: false,
                terminated: true
            }
        );
        assert_eq!(file.pane("proj", "alpha"), None);
        assert_eq!(file, store.flags());
    }

    /// A commit already inside its write when an actor arrives: the commit lands whole,
    /// then the actor's write lands over it.
    #[test]
    fn a_commit_inside_its_write_lands_before_a_racing_actor() {
        use std::sync::mpsc::channel;
        let dir = tempfile::tempdir().unwrap();
        let (store, _) = FlagStore::open(dir.path());
        let store = Arc::new(store);
        let read = store.read_lane("proj", "alpha");
        let (entered_tx, entered) = channel();
        let (release, release_rx) = channel::<()>();
        let committer = {
            let store = Arc::clone(&store);
            let epoch = read.epoch.clone();
            std::thread::spawn(move || {
                commit(&store, &epoch, || {
                    entered_tx.send(()).unwrap();
                    release_rx.recv().unwrap();
                })
            })
        };
        entered.recv().unwrap();
        let actor = {
            let store = Arc::clone(&store);
            std::thread::spawn(move || terminate(&store))
        };
        release.send(()).unwrap();
        assert_eq!(committer.join().unwrap(), Checked::Written);
        actor.join().unwrap();
        assert_eq!(read.epoch.stale(), Some(Why::Terminate), "bumped after");
        let file = store.load().unwrap();
        assert!(file.get("proj", "alpha").terminated);
        assert!(!file.get("proj", "alpha").live, "the actor's write is last");
        assert_eq!(file.pane("proj", "alpha"), None);
        assert_eq!(file, store.flags());
    }

    /// Started together, either order may win, but never a commit in between an actor's
    /// bump and its write: the lane always ends not live.
    #[test]
    fn an_actor_and_a_commit_started_together_never_interleave() {
        use std::sync::Barrier;
        for _ in 0..50 {
            let dir = tempfile::tempdir().unwrap();
            let (store, _) = FlagStore::open(dir.path());
            let store = Arc::new(store);
            let read = store.read_lane("proj", "alpha");
            let start = Arc::new(Barrier::new(2));
            let committer = {
                let (store, start) = (Arc::clone(&store), Arc::clone(&start));
                std::thread::spawn(move || {
                    start.wait();
                    commit(&store, &read.epoch, || {})
                })
            };
            let actor = {
                let (store, start) = (Arc::clone(&store), Arc::clone(&start));
                std::thread::spawn(move || {
                    start.wait();
                    terminate(&store);
                })
            };
            let got = committer.join().unwrap();
            actor.join().unwrap();
            assert!(
                matches!(
                    got,
                    Checked::Written | Checked::Stale(Stop::Actor(Why::Terminate))
                ),
                "{got:?}"
            );
            let flags = store.flags();
            assert!(flags.get("proj", "alpha").terminated);
            assert!(!flags.get("proj", "alpha").live, "{got:?}");
            assert_eq!(flags.pane("proj", "alpha"), None);
        }
    }

    /// A lane's flag, saved launch and epoch always come from the same write.
    #[test]
    fn read_lane_is_one_consistent_read() {
        let dir = tempfile::tempdir().unwrap();
        let (store, _) = FlagStore::open(dir.path());
        let store = Arc::new(store);
        store.read_lane("proj", "alpha");
        let writer = {
            let store = Arc::clone(&store);
            std::thread::spawn(move || {
                for n in 1..=60u64 {
                    store
                        .stop_lanes(Lanes::One("proj", "alpha"), Why::Release, |f| {
                            let odd = n % 2 == 1;
                            f.set(
                                "proj",
                                "alpha",
                                Flag {
                                    live: odd,
                                    terminated: false,
                                },
                            );
                            f.set_launch("proj", "alpha", odd.then_some(SavedLaunch::Shell));
                        })
                        .unwrap();
                }
            })
        };
        loop {
            let done = writer.is_finished();
            let read = store.read_lane("proj", "alpha");
            let odd = read.epoch.seen % 2 == 1;
            assert_eq!(read.flag.live, odd, "flag and epoch from one write");
            assert_eq!(
                read.launch.is_some(),
                odd,
                "launch and epoch from one write"
            );
            if done {
                break;
            }
        }
        writer.join().unwrap();
        assert_eq!(store.read_lane("proj", "alpha").epoch.seen, 60);
    }
}
