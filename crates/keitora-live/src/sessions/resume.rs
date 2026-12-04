//! The resume store: the conversation each worktree's session comes back in, per home.
//!
//! One `resume.db` in the home's `herdr_home` (the app's own file, never the user's
//! Keitora home), keyed by the resolved project name and the worktree. Claude's ids are
//! observed from its transcripts right before each Claude resolve
//! ([`ResumeStore::observe_claude`]); Codex's come from transfers
//! ([`ResumeStore::replace`]). A fresh start clears the row's id, which is then never
//! accepted again. Every DB error is swallowed (and logged): the store is best effort,
//! and a launch never fails on it.

use std::path::Path;
use std::sync::Mutex;

use keitora_core::locks::lock;
use keitora_core::resume::{resolve, ResolveInput, ResumeDecision};
use keitora_core::session::SessionKey;
use keitora_core::transfer::transcript::{encoded_cwd_dir_name, pick_jsonl, session_id_from_jsonl};
use keitora_tasks::{CliKind, LocalStore, ResumeRow};

/// The store's file in the home's `herdr_home`.
pub(crate) const FILE: &str = "resume.db";
/// Who wrote a transfer's id.
const TRANSFER_SOURCE: &str = "keitora:transfer";
/// Who wrote the id of a session brought over from the old app.
const MOVED_SOURCE: &str = "keitora:moved";
/// Who wrote an id observed from Claude's transcripts.
const CLAUDE_SOURCE: &str = "transcript:claude";

type Clock = Box<dyn Fn() -> i64 + Send + Sync>;

/// Where a resolve looks for a stored id's conversation: Claude's projects folder (its
/// transcripts) and Antigravity's `brain` folder (one folder per conversation). `None`: that
/// CLI's ids can't be checked, so they are never resumed.
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct TranscriptDirs<'a> {
    pub(crate) claude_projects: Option<&'a Path>,
    pub(crate) agy_brain: Option<&'a Path>,
}

/// The resume rows of one home.
pub(crate) struct ResumeStore {
    /// `None`: no DB could be opened at all (every call is then a no-op).
    db: Mutex<Option<LocalStore>>,
    /// Now, in Unix epoch milliseconds (a transfer's stamp).
    now_ms: Clock,
}

fn epoch_ms(t: std::time::SystemTime) -> i64 {
    t.duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| i64::try_from(d.as_millis()).unwrap_or(i64::MAX))
}

impl ResumeStore {
    /// The store in `<herdr_home>\resume.db` (created on demand). One that can't be opened
    /// falls back to an in-memory DB, and failing that to none; the second value says
    /// what happened then.
    pub(crate) fn open(herdr_home: &Path) -> (ResumeStore, Option<String>) {
        let path = herdr_home.join(FILE);
        #[allow(clippy::disallowed_methods)] // the app's own resume DB under its herdr home
        let opened = LocalStore::open(&path.to_string_lossy());
        let (db, note) = match opened {
            Ok(db) => (Some(db), None),
            Err(e) => {
                #[allow(clippy::disallowed_methods)] // an in-memory DB, no file
                let memory = LocalStore::open(":memory:");
                match memory {
                    Ok(db) => (
                        Some(db),
                        Some(format!(
                            "{}: {e}; keeping resume rows in memory",
                            path.display()
                        )),
                    ),
                    Err(m) => (
                        None,
                        Some(format!(
                            "{}: {e}; and no in-memory DB ({m}): nothing resumes",
                            path.display()
                        )),
                    ),
                }
            }
        };
        let store = ResumeStore {
            db: Mutex::new(db),
            now_ms: Box::new(|| epoch_ms(std::time::SystemTime::now())),
        };
        (store, note)
    }

    /// This store with its clock at `now_ms`.
    #[cfg(test)]
    pub(crate) fn with_clock(self, now_ms: impl Fn() -> i64 + Send + Sync + 'static) -> Self {
        ResumeStore {
            now_ms: Box::new(now_ms),
            ..self
        }
    }

    /// Run `f` on the DB; an error (or no DB) is logged as `what` and reads as `None`.
    fn with_db<T>(
        &self,
        what: &str,
        f: impl FnOnce(&LocalStore) -> keitora_tasks::Result<T>,
    ) -> Option<T> {
        let db = lock(&self.db);
        let db = db.as_ref()?;
        match f(db) {
            Ok(v) => Some(v),
            Err(e) => {
                eprintln!("keitora-app: the resume store ({what}): {e}");
                None
            }
        }
    }

    /// `key`'s row, if it has one.
    pub(crate) fn row(&self, key: &SessionKey) -> Option<ResumeRow> {
        self.with_db("read", |db| db.resume_get(&key.project, &key.worktree))
            .flatten()
    }

    /// Record the conversation Claude's transcripts say `key` last had: the newest
    /// transcript (not a subagent's) in `cwd`'s folder under `projects`, stamped with its
    /// mtime. The store keeps the newest observation, never takes back a cleared id, and
    /// resets a row another CLI wrote. Nothing to observe changes nothing.
    pub(crate) fn observe_claude(&self, key: &SessionKey, cwd: &Path, projects: &Path) {
        let Ok(encoded) = encoded_cwd_dir_name(cwd) else {
            return;
        };
        let Some(path) = pick_jsonl(&projects.join(encoded)) else {
            return;
        };
        let Some(id) = session_id_from_jsonl(&path) else {
            return;
        };
        let Ok(modified) = std::fs::metadata(&path).and_then(|m| m.modified()) else {
            return;
        };
        let mtime_ms = epoch_ms(modified);
        self.with_db("observe", |db| {
            db.resume_observe(
                &key.project,
                &key.worktree,
                CliKind::Claude,
                Some(&id),
                CLAUDE_SOURCE,
                true,
                mtime_ms,
            )
        });
    }

    /// Record a transfer's `id` for `key` as of now, over whatever the row held.
    pub(crate) fn replace(&self, key: &SessionKey, cli: CliKind, id: &str) -> Result<(), String> {
        let lock = lock(&self.db);
        let Some(db) = lock.as_ref() else {
            return Err("the resume store has no DB".into());
        };
        db.resume_replace(
            &key.project,
            &key.worktree,
            cli,
            id,
            TRANSFER_SOURCE,
            (self.now_ms)(),
        )
        .map_err(|e| e.to_string())
    }

    /// Take `row`, another store's (an older install's), for `key` when this store has no
    /// row for it, exactly as it is: its live id with its own source, presence and time,
    /// and its cleared id, so a fresh start asked for there stays asked for. One statement
    /// ([`LocalStore::resume_import`]), so a row lands whole or not at all. A row this
    /// store already has is kept untouched, and a row with no id at all is nothing to
    /// take. True when it took the row.
    pub(crate) fn import(&self, key: &SessionKey, row: &ResumeRow) -> Result<bool, String> {
        if row.session_id.is_none() && row.cleared_id.is_none() {
            return Ok(false);
        }
        let lock = lock(&self.db);
        let Some(db) = lock.as_ref() else {
            return Err("the resume store has no DB".into());
        };
        db.resume_import(&key.project, &key.worktree, row)
            .map_err(|e| e.to_string())
    }

    /// Record the conversation `id` a session brought over from the old app had, over the row
    /// `unchanged` still knows (`None`: no row). A row changed since is kept, and answers
    /// false; the very row this writes answers true again.
    pub(crate) fn import_moved(
        &self,
        key: &SessionKey,
        cli: CliKind,
        id: &str,
        unchanged: impl Fn(Option<&ResumeRow>) -> bool,
    ) -> Result<bool, String> {
        let lock = lock(&self.db);
        let Some(db) = lock.as_ref() else {
            return Err("the resume store has no DB".into());
        };
        let row = db
            .resume_get(&key.project, &key.worktree)
            .map_err(|e| e.to_string())?;
        let ours = |r: &ResumeRow| {
            r.cli == cli && r.session_id.as_deref() == Some(id) && r.source == MOVED_SOURCE
        };
        if row.as_ref().is_some_and(ours) {
            return Ok(true);
        }
        if !unchanged(row.as_ref()) {
            return Ok(false);
        }
        db.resume_replace(
            &key.project,
            &key.worktree,
            cli,
            id,
            MOVED_SOURCE,
            (self.now_ms)(),
        )
        .map_err(|e| e.to_string())?;
        Ok(true)
    }

    /// Copy the whole store, as it is now, to a new file at `to`.
    pub(crate) fn copy_into(&self, to: &Path) -> Result<(), String> {
        match lock(&self.db).as_ref() {
            Some(db) => db.copy_into(to).map_err(|e| e.to_string()),
            None => Err("the resume store has no DB".into()),
        }
    }

    /// Forget `key`'s conversation: its id becomes the cleared one, never accepted again.
    pub(crate) fn clear(&self, key: &SessionKey) {
        self.with_db("clear", |db| db.resume_clear(&key.project, &key.worktree));
    }

    /// How `key`'s `cli` agent in `cwd` launches, from its row, the registry's id, Claude's
    /// transcripts and Antigravity's conversations (`dirs`). Writes nothing.
    pub(crate) fn resolve(
        &self,
        key: &SessionKey,
        cwd: &Path,
        cli: CliKind,
        registry_id: Option<&str>,
        dirs: TranscriptDirs<'_>,
        fresh: bool,
    ) -> ResumeDecision {
        let row = self.row(key);
        resolve(&ResolveInput {
            fresh,
            cli,
            cwd,
            row: row.as_ref(),
            registry_id,
            projects_dir: dirs.claude_projects,
            antigravity_dir: dirs.agy_brain,
        })
    }
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicI64, Ordering};
    use std::sync::Arc;
    use std::time::{Duration, SystemTime};

    use super::*;

    struct Rig {
        _tmp: tempfile::TempDir,
        herdr_home: PathBuf,
        cwd: PathBuf,
        projects: PathBuf,
        now: Arc<AtomicI64>,
        store: ResumeStore,
    }

    fn key() -> SessionKey {
        SessionKey {
            project: "proj".into(),
            worktree: "alpha".into(),
        }
    }

    /// `n` seconds after a fixed base time.
    fn at(n: u64) -> SystemTime {
        SystemTime::UNIX_EPOCH + Duration::from_secs(1_700_000_000 + n)
    }

    fn rig() -> Rig {
        let tmp = tempfile::TempDir::new().unwrap();
        let herdr_home = tmp.path().join("herdr");
        let cwd = tmp.path().join("repos").join("alpha");
        std::fs::create_dir_all(&cwd).unwrap();
        let projects = tmp.path().join("user").join(".claude").join("projects");
        let now = Arc::new(AtomicI64::new(epoch_ms(at(100))));
        let clock = Arc::clone(&now);
        let (store, note) = ResumeStore::open(&herdr_home);
        assert_eq!(note, None);
        let store = store.with_clock(move || clock.load(Ordering::SeqCst));
        Rig {
            _tmp: tmp,
            herdr_home,
            cwd,
            projects,
            now,
            store,
        }
    }

    impl Rig {
        /// Write `<id>.jsonl` in the worktree's transcript folder, modified at `mtime`.
        fn transcript(&self, id: &str, mtime: SystemTime) {
            let dir = self.projects.join(encoded_cwd_dir_name(&self.cwd).unwrap());
            std::fs::create_dir_all(&dir).unwrap();
            let file = dir.join(format!("{id}.jsonl"));
            std::fs::write(&file, "{}\n").unwrap();
            let f = std::fs::File::options().write(true).open(&file).unwrap();
            f.set_modified(mtime).unwrap();
        }

        fn observe(&self) {
            self.store.observe_claude(&key(), &self.cwd, &self.projects);
        }

        fn ids(&self) -> (Option<String>, Option<String>) {
            let row = self.store.row(&key()).unwrap();
            (row.session_id, row.cleared_id)
        }
    }

    #[test]
    fn open_creates_resume_db_in_the_herdr_home() {
        let r = rig();
        assert!(r.herdr_home.join(FILE).is_file());
        assert_eq!(r.store.row(&key()), None);
    }

    #[test]
    fn a_store_that_cannot_open_its_file_keeps_rows_in_memory() {
        let tmp = tempfile::TempDir::new().unwrap();
        // A file where the folder should be: the DB can't be created under it.
        let blocked = tmp.path().join("herdr");
        std::fs::write(&blocked, "not a folder").unwrap();
        let (store, note) = ResumeStore::open(&blocked);
        assert!(note.unwrap().contains("in memory"));
        store.replace(&key(), CliKind::Codex, "thr-1").unwrap();
        assert_eq!(
            store.row(&key()).unwrap().session_id.as_deref(),
            Some("thr-1")
        );
    }

    #[test]
    fn observe_picks_the_newest_transcript_that_is_not_a_subagents() {
        let r = rig();
        r.transcript("older-1", at(10));
        r.transcript("newest-1", at(20));
        r.transcript("agent-sub-1", at(30));
        r.observe();
        let row = r.store.row(&key()).unwrap();
        assert_eq!(row.cli, CliKind::Claude);
        assert_eq!(row.session_id.as_deref(), Some("newest-1"));
        assert_eq!(row.source, "transcript:claude");
        assert_eq!(row.observed_at, epoch_ms(at(20)));
    }

    #[test]
    fn a_moved_conversation_replaces_only_the_row_it_saw() {
        let r = rig();
        let import = |id: &str, seen: Option<ResumeRow>| {
            r.store
                .import_moved(&key(), CliKind::Claude, id, |now| now == seen.as_ref())
                .unwrap()
        };
        assert!(import("old-1", None));
        let row = r.store.row(&key()).unwrap();
        assert_eq!(row.session_id.as_deref(), Some("old-1"));
        assert_eq!(row.source, "keitora:moved");
        // Writing it again changes nothing.
        r.now.fetch_add(5, Ordering::SeqCst);
        assert!(import("old-1", None));
        assert_eq!(r.store.row(&key()), Some(row.clone()));
        // Changed since it was seen: kept.
        r.store.replace(&key(), CliKind::Codex, "new-1").unwrap();
        let changed = r.store.row(&key()).unwrap();
        assert!(!import("old-2", Some(row)));
        assert_eq!(r.store.row(&key()), Some(changed.clone()));
        assert!(import("old-2", Some(changed)));
        assert_eq!(r.ids(), (Some("old-2".into()), None));
    }

    #[test]
    fn nothing_to_observe_writes_no_row() {
        let r = rig();
        r.observe();
        assert_eq!(r.store.row(&key()), None);
    }

    #[test]
    fn a_newer_transcript_after_a_clear_command_replaces_the_id() {
        let r = rig();
        r.transcript("first-1", at(10));
        r.observe();
        // `/clear` starts a new transcript in the same worktree.
        r.transcript("second-1", at(20));
        r.observe();
        assert_eq!(r.ids(), (Some("second-1".into()), None));
    }

    #[test]
    fn an_older_transcript_does_not_replace_a_transfers_id() {
        let r = rig();
        r.transcript("claude-1", at(10));
        r.observe();
        r.now.store(epoch_ms(at(50)), Ordering::SeqCst);
        r.store.replace(&key(), CliKind::Codex, "thr-1").unwrap();
        r.observe();
        let row = r.store.row(&key()).unwrap();
        assert_eq!(
            (row.cli, row.session_id.as_deref()),
            (CliKind::Codex, Some("thr-1"))
        );
        assert_eq!(row.source, "keitora:transfer");
        // A later Claude conversation does win.
        r.transcript("claude-2", at(60));
        r.observe();
        let row = r.store.row(&key()).unwrap();
        assert_eq!(
            (row.cli, row.session_id.as_deref()),
            (CliKind::Claude, Some("claude-2"))
        );
    }

    #[test]
    fn a_cleared_id_is_never_accepted_again() {
        let r = rig();
        r.transcript("first-1", at(10));
        r.observe();
        r.store.clear(&key());
        assert_eq!(r.ids(), (None, Some("first-1".into())));
        // Even touched later, the same conversation stays cleared.
        r.transcript("first-1", at(30));
        r.observe();
        assert_eq!(r.ids(), (None, Some("first-1".into())));
        // A new one is taken.
        r.transcript("second-1", at(40));
        r.observe();
        assert_eq!(r.ids(), (Some("second-1".into()), Some("first-1".into())));
    }

    #[test]
    fn a_cli_change_resets_the_row() {
        let r = rig();
        r.store.replace(&key(), CliKind::Codex, "thr-1").unwrap();
        r.store.clear(&key());
        assert_eq!(r.ids(), (None, Some("thr-1".into())));
        r.transcript("claude-1", at(200));
        r.observe();
        let row = r.store.row(&key()).unwrap();
        assert_eq!(row.cli, CliKind::Claude);
        assert_eq!(
            (row.session_id.as_deref(), row.cleared_id.as_deref()),
            (Some("claude-1"), None)
        );
    }

    #[test]
    fn resolve_reads_the_row_and_writes_nothing() {
        let r = rig();
        let dirs = TranscriptDirs {
            claude_projects: Some(&r.projects),
            agy_brain: None,
        };
        let resolve = |fresh| {
            r.store
                .resolve(&key(), &r.cwd, CliKind::Claude, None, dirs, fresh)
        };
        assert_eq!(resolve(false), ResumeDecision::Fresh);
        assert_eq!(r.store.row(&key()), None, "a resolve observes nothing");
        r.transcript("first-1", at(10));
        r.observe();
        assert_eq!(
            resolve(false),
            ResumeDecision::Resume {
                cli: CliKind::Claude,
                id: "first-1".into()
            }
        );
        assert_eq!(resolve(true), ResumeDecision::Fresh);
        assert_eq!(r.ids(), (Some("first-1".into()), None), "nothing cleared");
    }

    /// Antigravity resumes the registry's id only when its `brain\<id>` folder is there;
    /// with no such folder, or no brain folder known, it starts fresh
    /// (never `-c`: the brain folder is shared by every workspace).
    #[test]
    fn antigravity_resumes_an_id_whose_brain_folder_exists() {
        let r = rig();
        let brain = r.cwd.parent().unwrap().join("brain");
        let id = "0b9e6c3e-1f2a";
        let resolve = |agy_brain: Option<&Path>, fresh| {
            let dirs = TranscriptDirs {
                claude_projects: Some(&r.projects),
                agy_brain,
            };
            r.store
                .resolve(&key(), &r.cwd, CliKind::Antigravity, Some(id), dirs, fresh)
        };
        assert_eq!(resolve(Some(&brain), false), ResumeDecision::Fresh);
        std::fs::create_dir_all(brain.join(id)).unwrap();
        assert_eq!(
            resolve(Some(&brain), false),
            ResumeDecision::Resume {
                cli: CliKind::Antigravity,
                id: id.into()
            }
        );
        assert_eq!(resolve(Some(&brain), true), ResumeDecision::Fresh);
        assert_eq!(
            resolve(None, false),
            ResumeDecision::Fresh,
            "no brain folder"
        );
    }

    fn foreign(session: Option<&str>, cleared: Option<&str>) -> ResumeRow {
        ResumeRow {
            cli: CliKind::Claude,
            session_id: session.map(str::to_string),
            source: "herdr:claude".into(),
            agent_present: false,
            cleared_id: cleared.map(str::to_string),
            observed_at: 1_600_000_000_000,
        }
    }

    #[test]
    fn import_takes_a_foreign_row_with_its_own_stamp_and_cleared_id() {
        let r = rig();
        assert_eq!(
            r.store
                .import(&key(), &foreign(Some("new-1"), Some("old-1"))),
            Ok(true)
        );
        let row = r.store.row(&key()).unwrap();
        assert_eq!(row, foreign(Some("new-1"), Some("old-1")));
        // A cleared-only row stays cleared: nothing to resume, the old id never taken back.
        let other = SessionKey {
            project: "proj".into(),
            worktree: "bravo".into(),
        };
        assert_eq!(
            r.store.import(&other, &foreign(None, Some("gone-1"))),
            Ok(true)
        );
        assert_eq!(r.store.row(&other).unwrap(), foreign(None, Some("gone-1")));
    }

    #[test]
    fn import_never_overwrites_a_row_the_store_has() {
        let r = rig();
        r.store.replace(&key(), CliKind::Codex, "mine-1").unwrap();
        let before = r.store.row(&key());
        assert_eq!(
            r.store.import(&key(), &foreign(Some("theirs-1"), None)),
            Ok(false)
        );
        assert_eq!(r.store.row(&key()), before);
        // An empty row is nothing to take.
        let empty = SessionKey {
            project: "proj".into(),
            worktree: "charlie".into(),
        };
        assert_eq!(r.store.import(&empty, &foreign(None, None)), Ok(false));
        assert_eq!(r.store.row(&empty), None);
    }
}
