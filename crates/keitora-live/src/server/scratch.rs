//! Scratch pane lifecycle: the ledger, create, close, a guard that closes on drop,
//! and a sweep for leftovers.
//!
//! Safety rules this module carries:
//! - A ledger entry is appended **before** each `workspace create`, then the
//!   returned ids are recorded, so a crash mid-create still leaves a trace.
//! - The sweep closes a pane when **both** its id and its normalised cwd match a
//!   ledger entry that was created and never closed. herdr may reuse ids, and
//!   the cwd (a temp dir outside every worktree) is what makes a pane ours.
//! - It also closes a pane whose normalised cwd matches an `Intent` with no
//!   `Created` and no `Closed` record for that cwd: a create that timed out, or
//!   an app that died mid-create, leaves only the intent, yet herdr may still
//!   have made the pane. The cwd `<root>\<run>\<n>` is unique to one create
//!   (`n` only goes up within a run), so for an intent-only entry the cwd
//!   alone makes the pane ours.
//! - The sweep never touches a run whose process is still alive as another
//!   `keitora-app.exe` (a second instance, or a smoke run beside the app): its
//!   panes are that process's to close. A dead run's leftovers are granted for
//!   `pane close` only, and only when their cwd lies under the scratch root.
//! - Every pane this run creates is admitted to [`OwnedPanes`] from its
//!   `Created` record, and released once closed.
//!
//! [`OwnedPanes`]: crate::server::owned::OwnedPanes
//! - The caller checks the server is up once, before the first create; after
//!   that a down server shows up as the failing call's own error.
//! - Only `Intent` records are synced to disk before the create they announce;
//!   `Created` and `Closed` records go through the same append handle unsynced.

use std::collections::HashSet;
use std::fs::{File, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex};

use serde::{Deserialize, Serialize};

use crate::server::herdr::{is_under, normalize_path, HerdrClient, HerdrError, PaneInfo};
use keitora_terminal::text::{strip_verbatim, unix_secs};

pub use keitora_terminal::temp::app_temp_root;

/// Where Scratch pane cwds and the ledger live: `<tmp>\keitora\scratch`.
pub fn scratch_root() -> PathBuf {
    app_temp_root().join("scratch")
}

/// The image name of the app; a live run under it is never swept.
pub const APP_IMAGE: &str = if cfg!(windows) {
    "keitora-app.exe"
} else {
    "keitora-app"
};

/// A folder's spelling where a match grants something (a close, a create): without case or
/// separators on Windows, where they tell no two folders apart; exact elsewhere.
pub(crate) fn grant_key(path: &str) -> String {
    if cfg!(windows) {
        return normalize_path(path);
    }
    match path.trim_end_matches('/') {
        "" if !path.is_empty() => "/".into(),
        p => p.into(),
    }
}

/// Whether `path` is `root` or lies under it, where that grants something ([`grant_key`]).
pub(crate) fn granted_under(path: &str, root: &str) -> bool {
    if cfg!(windows) {
        return is_under(path, root);
    }
    let (path, root) = (grant_key(path), grant_key(root));
    !root.is_empty()
        && !path.split('/').any(|part| part == "..")
        && path
            .strip_prefix(root.as_str())
            .is_some_and(|rest| rest.is_empty() || rest.starts_with('/') || root == "/")
}

/// A run id: unix seconds and the PID, unique per process start.
pub fn new_run_id() -> String {
    format!("{}-{}", unix_secs(), std::process::id())
}

/// The PID a run id ends with (`<secs>-<pid>`).
pub fn run_pid(run: &str) -> Option<u32> {
    run.rsplit_once('-')?.1.parse().ok()
}

/// What the sweep asks the OS about a run's process. Faked in tests.
pub trait ProcessQuery: Send + Sync {
    /// The image file name ([`APP_IMAGE`] for the app) of live process `pid`, or
    /// `None` when no such process is running.
    fn image_of(&self, pid: u32) -> Option<String>;
}

/// The real query: on Windows the process opened by PID, or a Toolhelp snapshot when it
/// cannot be; on a Mac the process's facts. One that runs but can't be read counts as the
/// app, so its run stays protected. Elsewhere it knows no process, so nothing is protected.
pub struct OsProcesses;

impl ProcessQuery for OsProcesses {
    #[cfg(windows)]
    fn image_of(&self, pid: u32) -> Option<String> {
        crate::server::winproc::image_name(pid)
    }

    #[cfg(target_os = "macos")]
    fn image_of(&self, pid: u32) -> Option<String> {
        let facts = crate::server::mac::process::facts(pid)?;
        match facts.image.rsplit('/').next() {
            Some(name) if !name.is_empty() => Some(name.to_string()),
            _ => Some(APP_IMAGE.to_string()),
        }
    }

    #[cfg(not(any(windows, target_os = "macos")))]
    fn image_of(&self, _pid: u32) -> Option<String> {
        None
    }
}

/// Whether `run` belongs to another live instance of the app: its PID is alive
/// and runs [`APP_IMAGE`]. `own_run` is never protected (its leftovers are ours).
pub fn run_is_protected(run: &str, own_run: &str, procs: &dyn ProcessQuery) -> bool {
    if run == own_run {
        return false;
    }
    run_pid(run)
        .and_then(|pid| procs.image_of(pid))
        .is_some_and(|image| image.eq_ignore_ascii_case(APP_IMAGE))
}

/// One line of `ledger.jsonl`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "event", rename_all = "snake_case")]
pub enum LedgerEntry {
    /// About to run `workspace create --cwd <cwd>`.
    Intent { run: String, n: u32, cwd: String },
    /// herdr returned these ids for it.
    Created {
        run: String,
        n: u32,
        cwd: String,
        workspace_id: String,
        pane_id: String,
        terminal_id: String,
    },
    /// The pane was closed (or found already gone).
    Closed {
        run: String,
        pane_id: String,
        cwd: String,
    },
}

/// The append-only ledger file, with one append handle opened on first use.
#[derive(Debug)]
pub struct Ledger {
    pub path: PathBuf,
    file: Mutex<Option<File>>,
}

impl Ledger {
    pub fn new(path: PathBuf) -> Self {
        Self {
            path,
            file: Mutex::new(None),
        }
    }

    /// Append one entry as one write. An `Intent` is also synced to disk
    /// before returning: it must survive a crash during the create it
    /// announces.
    pub fn append(&self, entry: &LedgerEntry) -> std::io::Result<()> {
        let mut line = serde_json::to_string(entry).map_err(std::io::Error::other)?;
        line.push('\n');
        let mut guard = self
            .file
            .lock()
            .map_err(|_| std::io::Error::other("ledger lock poisoned"))?;
        let f = match &mut *guard {
            Some(f) => f,
            slot => {
                if let Some(dir) = self.path.parent() {
                    std::fs::create_dir_all(dir)?;
                }
                slot.insert(
                    OpenOptions::new()
                        .create(true)
                        .append(true)
                        .open(&self.path)?,
                )
            }
        };
        f.write_all(line.as_bytes())?;
        if matches!(entry, LedgerEntry::Intent { .. }) {
            f.sync_data()?;
        }
        Ok(())
    }

    /// Every readable entry; a missing file is empty. Garbage lines (invalid
    /// UTF-8 from a torn write included) are skipped without hiding the
    /// entries after them.
    pub fn read_all(&self) -> std::io::Result<Vec<LedgerEntry>> {
        let bytes = match std::fs::read(&self.path) {
            Ok(b) => b,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
            Err(e) => return Err(e),
        };
        Ok(bytes
            .split(|&b| b == b'\n')
            .filter_map(|l| serde_json::from_slice(l.trim_ascii()).ok())
            .collect())
    }
}

/// The live panes to close:
/// - created in the ledger, never closed there, and present in `live` with the
///   same pane id **and** the same normalised cwd; or
/// - present in `live` with the normalised cwd of an `Intent` that has neither
///   a `Created` nor a `Closed` record for that cwd (a create that never
///   recorded its ids, though herdr may still have made the pane).
pub fn sweep_targets(entries: &[LedgerEntry], live: &[PaneInfo]) -> Vec<PaneInfo> {
    sweep_targets_skipping(entries, live, |_| false)
}

/// [`sweep_targets`], leaving out every `Intent` and `Created` record of a run
/// `protected` names, so a live instance's panes are never matched. Its
/// `Closed` records still count.
pub fn sweep_targets_skipping(
    entries: &[LedgerEntry],
    live: &[PaneInfo],
    mut protected: impl FnMut(&str) -> bool,
) -> Vec<PaneInfo> {
    let key = |pane: &str, cwd: &str| (pane.to_string(), grant_key(cwd));
    let mut closed: HashSet<(String, String)> = HashSet::new();
    let mut settled_cwds: HashSet<String> = HashSet::new();
    let mut created: Vec<(String, String)> = Vec::new();
    let mut intents: Vec<String> = Vec::new();
    for e in entries {
        match e {
            LedgerEntry::Closed { pane_id, cwd, .. } => {
                closed.insert(key(pane_id, cwd));
                settled_cwds.insert(grant_key(cwd));
            }
            LedgerEntry::Created {
                run, pane_id, cwd, ..
            } => {
                settled_cwds.insert(grant_key(cwd));
                if !protected(run) {
                    created.push(key(pane_id, cwd));
                }
            }
            LedgerEntry::Intent { run, cwd, .. } => {
                if !protected(run) {
                    intents.push(grant_key(cwd));
                }
            }
        }
    }
    let open: HashSet<(String, String)> = created
        .into_iter()
        .filter(|k| !closed.contains(k))
        .collect();
    let intent_only: HashSet<String> = intents
        .into_iter()
        .filter(|c| !settled_cwds.contains(c))
        .collect();
    live.iter()
        .filter(|p| {
            p.cwd.as_deref().is_some_and(|cwd| {
                open.contains(&key(&p.pane_id, cwd)) || intent_only.contains(&grant_key(cwd))
            })
        })
        .cloned()
        .collect()
}

/// `root` in the long, canonical spelling herdr reports pane cwds in (an 8.3
/// short `%TEMP%` becomes its long form), without a `\\?\` prefix. Falls back
/// to `root` as given when it cannot be resolved (it does not exist yet).
pub fn canonical_root(root: &Path) -> PathBuf {
    std::fs::canonicalize(root)
        .map(|p| PathBuf::from(strip_verbatim(&p.to_string_lossy())))
        .unwrap_or_else(|_| root.to_path_buf())
}

/// Whether pane `p`'s cwd lies under `root`.
fn pane_under(p: &PaneInfo, root: &str) -> bool {
    p.cwd.as_deref().is_some_and(|c| granted_under(c, root))
}

/// The live panes whose cwd lies under `root` (for verifying nothing leaked).
pub fn panes_under(live: &[PaneInfo], root: &str) -> Vec<PaneInfo> {
    live.iter()
        .filter(|p| pane_under(p, root))
        .cloned()
        .collect()
}

/// How many of `panes` have their cwd under `root`.
pub fn count_under(panes: &[PaneInfo], root: &str) -> usize {
    panes.iter().filter(|p| pane_under(p, root)).count()
}

/// A Scratch pane this process created.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScratchPane {
    pub workspace_id: String,
    pub pane_id: String,
    pub terminal_id: String,
    /// The cwd as passed to `workspace create`.
    pub cwd: String,
    pub n: u32,
}

/// What a scratch operation can fail with.
#[derive(Debug)]
pub enum ScratchError {
    Herdr(HerdrError),
    Io(std::io::Error),
}

impl std::fmt::Display for ScratchError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ScratchError::Herdr(e) => e.fmt(f),
            ScratchError::Io(e) => write!(f, "scratch io: {e}"),
        }
    }
}

impl std::error::Error for ScratchError {}

impl From<HerdrError> for ScratchError {
    fn from(e: HerdrError) -> Self {
        ScratchError::Herdr(e)
    }
}

impl From<std::io::Error> for ScratchError {
    fn from(e: std::io::Error) -> Self {
        ScratchError::Io(e)
    }
}

/// The result of a sweep.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct SweepReport {
    pub closed: Vec<PaneInfo>,
    pub failed: Vec<(PaneInfo, String)>,
}

/// Creates and cleans up Scratch panes for one run.
#[derive(Clone)]
pub struct Scratch {
    client: HerdrClient,
    ledger: Arc<Ledger>,
    /// The root in its long, canonical spelling (resolved once).
    root: PathBuf,
    run_id: String,
    /// The last pane number handed out; only goes up.
    counter: Arc<AtomicU32>,
    procs: Arc<dyn ProcessQuery>,
}

impl Scratch {
    /// A run rooted at `root` (normally [`scratch_root`]); the ledger is
    /// `<root>\ledger.jsonl`, pane cwds are `<root>\<run>\<n>`. The root is
    /// created and resolved to its long, canonical spelling here, once, so a
    /// cwd under it already compares equal to herdr's report of it. The
    /// client's [`crate::server::owned::OwnedPanes`] then refuses a create anywhere
    /// else.
    pub fn new(
        client: HerdrClient,
        root: PathBuf,
        run_id: String,
        procs: Arc<dyn ProcessQuery>,
    ) -> Self {
        let _ = std::fs::create_dir_all(&root);
        let root = canonical_root(&root);
        client.owned().set_create_root(root.clone());
        Self {
            ledger: Arc::new(Ledger::new(root.join("ledger.jsonl"))),
            client,
            root,
            run_id,
            counter: Arc::new(AtomicU32::new(0)),
            procs,
        }
    }

    pub fn client(&self) -> &HerdrClient {
        &self.client
    }

    pub fn ledger(&self) -> &Ledger {
        &self.ledger
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    pub fn run_id(&self) -> &str {
        &self.run_id
    }

    /// Create the next Scratch pane: take a fresh number, make its temp dir,
    /// ledger the intent, create the workspace, ledger the ids and admit the
    /// pane as ours. Returns a guard that closes it on drop. A failed create
    /// still uses up its number, so no cwd is ever reused.
    pub fn create(&self) -> Result<ScratchGuard, ScratchError> {
        let n = self.counter.fetch_add(1, Ordering::Relaxed) + 1;
        let dir = self.root.join(&self.run_id).join(n.to_string());
        std::fs::create_dir_all(&dir)?;
        let cwd = dir.to_string_lossy().into_owned();
        self.ledger.append(&LedgerEntry::Intent {
            run: self.run_id.clone(),
            n,
            cwd: cwd.clone(),
        })?;
        let info = self.client.workspace_create(&cwd)?;
        let pane = ScratchPane {
            workspace_id: info.workspace_id,
            pane_id: info.pane_id,
            terminal_id: info.terminal_id,
            cwd,
            n,
        };
        let created = LedgerEntry::Created {
            run: self.run_id.clone(),
            n,
            cwd: pane.cwd.clone(),
            workspace_id: pane.workspace_id.clone(),
            pane_id: pane.pane_id.clone(),
            terminal_id: pane.terminal_id.clone(),
        };
        let ledgered = self.ledger.append(&created);
        // Ours either way (this create made it), so it can be closed; a pane
        // that cannot be ledgered is closed at once rather than leaked.
        self.client.owned().admit(&created, &self.run_id);
        if let Err(e) = ledgered {
            if self.client.pane_close(&pane.pane_id).is_ok() {
                self.client.owned().release(&pane.pane_id);
            }
            return Err(e.into());
        }
        Ok(ScratchGuard {
            scratch: self.clone(),
            pane,
            armed: true,
        })
    }

    /// Close a Scratch pane (`pane_not_found` is success) and ledger it.
    pub fn close(&self, pane: &ScratchPane) -> Result<(), ScratchError> {
        self.client.pane_close(&pane.pane_id)?;
        self.client.owned().release(&pane.pane_id);
        self.ledger.append(&LedgerEntry::Closed {
            run: self.run_id.clone(),
            pane_id: pane.pane_id.clone(),
            cwd: pane.cwd.clone(),
        })?;
        Ok(())
    }

    /// Close leftover panes from any run in the ledger (see [`sweep_targets`]),
    /// except a run still alive as another app instance. Only panes whose cwd
    /// lies under the scratch root are touched.
    pub fn sweep(&self) -> Result<SweepReport, ScratchError> {
        let entries = self.ledger.read_all()?;
        if !entries
            .iter()
            .any(|e| matches!(e, LedgerEntry::Created { .. } | LedgerEntry::Intent { .. }))
        {
            return Ok(SweepReport::default());
        }
        let live = self.client.pane_list()?;
        let mut report = SweepReport::default();
        let mut verdicts: std::collections::HashMap<String, bool> = Default::default();
        let protected = |run: &str| {
            *verdicts
                .entry(run.to_string())
                .or_insert_with(|| run_is_protected(run, &self.run_id, self.procs.as_ref()))
        };
        let root = self.root.to_string_lossy().into_owned();
        let targets: Vec<PaneInfo> = sweep_targets_skipping(&entries, &live, protected)
            .into_iter()
            .filter(|p| p.cwd.as_deref().is_some_and(|c| granted_under(c, &root)))
            .collect();
        for pane in targets {
            let cwd = pane.cwd.clone().unwrap_or_default();
            let granted = !self.client.owned().owns_pane(&pane.pane_id);
            if granted {
                self.client.owned().grant_sweep(&pane.pane_id);
            }
            let closed = self.client.pane_close(&pane.pane_id);
            if granted || closed.is_ok() {
                self.client.owned().release(&pane.pane_id);
            }
            match closed {
                Ok(()) => {
                    self.ledger.append(&LedgerEntry::Closed {
                        run: self.run_id.clone(),
                        pane_id: pane.pane_id.clone(),
                        cwd,
                    })?;
                    report.closed.push(pane);
                }
                Err(e) => report.failed.push((pane, e.to_string())),
            }
        }
        Ok(report)
    }
}

/// Owns one Scratch pane. On drop (including a panic unwind) it closes the
/// pane.
pub struct ScratchGuard {
    scratch: Scratch,
    pane: ScratchPane,
    armed: bool,
}

impl ScratchGuard {
    pub fn pane(&self) -> &ScratchPane {
        &self.pane
    }

    /// Close now and report the result; the drop then does nothing.
    pub fn close(mut self) -> Result<(), ScratchError> {
        self.armed = false;
        self.scratch.close(&self.pane)
    }
}

impl Drop for ScratchGuard {
    fn drop(&mut self) {
        if std::mem::take(&mut self.armed) {
            if let Err(e) = self.scratch.close(&self.pane) {
                eprintln!(
                    "keitora-terminal: scratch pane {} close failed: {e} (the next sweep retries)",
                    self.pane.pane_id
                );
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::server::herdr::tests::FakeRunner;
    use crate::server::owned::OwnedPanes;
    use std::sync::Arc;

    fn pane(id: &str, cwd: Option<&str>) -> PaneInfo {
        PaneInfo {
            workspace_id: id.split(':').next().unwrap().into(),
            pane_id: id.into(),
            terminal_id: format!("term_{id}"),
            cwd: cwd.map(str::to_string),
        }
    }

    fn created(pane_id: &str, cwd: &str) -> LedgerEntry {
        LedgerEntry::Created {
            run: "r".into(),
            n: 1,
            cwd: cwd.into(),
            workspace_id: "w".into(),
            pane_id: pane_id.into(),
            terminal_id: "t".into(),
        }
    }

    #[test]
    fn ledger_round_trips_and_skips_garbage() {
        let dir = tempfile::tempdir().unwrap();
        let ledger = Ledger::new(dir.path().join("sub").join("ledger.jsonl"));
        assert!(ledger.read_all().unwrap().is_empty());
        let a = LedgerEntry::Intent {
            run: "r".into(),
            n: 1,
            cwd: r"C:\t\1".into(),
        };
        let b = created("w1:p1", r"C:\t\1");
        ledger.append(&a).unwrap();
        std::fs::OpenOptions::new()
            .append(true)
            .open(&ledger.path)
            .unwrap()
            .write_all(b"not json\n\n")
            .unwrap();
        ledger.append(&b).unwrap();
        assert_eq!(ledger.read_all().unwrap(), vec![a, b]);
        let text = std::fs::read_to_string(&ledger.path).unwrap();
        assert!(text.starts_with(r#"{"event":"intent","#), "{text}");
    }

    #[cfg(windows)]
    #[test]
    fn sweep_needs_both_id_and_cwd_and_skips_closed() {
        let entries = vec![
            created("w1:p1", r"C:\Tmp\poc\r\1"),
            created("w2:p1", r"C:\Tmp\poc\r\2"),
            created("w3:p1", r"C:\Tmp\poc\r\3"),
            LedgerEntry::Closed {
                run: "r".into(),
                pane_id: "w3:p1".into(),
                cwd: r"C:\Tmp\poc\r\3".into(),
            },
            LedgerEntry::Intent {
                run: "r".into(),
                n: 4,
                cwd: r"C:\Tmp\poc\r\4".into(),
            },
        ];
        let live = vec![
            // Ours, reported in herdr's verbatim form.
            pane("w1:p1", Some(r"\\?\c:\tmp\POC\r\1\")),
            // Same id, someone else's cwd (a reused id): never touched.
            pane("w2:p1", Some(r"D:\repos\proj\wt")),
            // Closed already in the ledger.
            pane("w3:p1", Some(r"C:\Tmp\poc\r\3")),
            // Only an intent, no id: matched by its scratch-unique cwd.
            pane("w4:p1", Some(r"C:\Tmp\poc\r\4")),
            // Right cwd, wrong id.
            pane("w9:p9", Some(r"C:\Tmp\poc\r\1")),
            // No cwd.
            pane("w1:p1", None),
        ];
        assert_eq!(
            sweep_targets(&entries, &live),
            vec![
                pane("w1:p1", Some(r"\\?\c:\tmp\POC\r\1\")),
                pane("w4:p1", Some(r"C:\Tmp\poc\r\4")),
            ]
        );
    }

    #[cfg(windows)]
    #[test]
    fn sweep_closes_intent_only_panes_by_cwd_but_not_settled_ones() {
        let intent = |n: u32| LedgerEntry::Intent {
            run: "r".into(),
            n,
            cwd: format!(r"C:\Tmp\poc\r\{n}"),
        };
        let entries = vec![
            // A create that timed out: only the intent.
            intent(1),
            // Intent then Created: the both-ids rule applies, not the cwd.
            intent(2),
            created("w2:p1", r"C:\Tmp\poc\r\2"),
            // An intent-only pane an earlier sweep already closed.
            intent(3),
            LedgerEntry::Closed {
                run: "r".into(),
                pane_id: "w3:p1".into(),
                cwd: r"C:\Tmp\poc\r\3".into(),
            },
        ];
        let live = vec![
            pane("w1:p1", Some(r"\\?\C:\tmp\poc\R\1")),
            // Created under another id: the cwd alone does not make it ours.
            pane("w8:p1", Some(r"C:\Tmp\poc\r\2")),
            pane("w3:p1", Some(r"C:\Tmp\poc\r\3")),
            // Not a scratch cwd at all.
            pane("w5:p1", Some(r"D:\repos\proj")),
            pane("w6:p1", None),
        ];
        assert_eq!(
            sweep_targets(&entries, &live),
            vec![pane("w1:p1", Some(r"\\?\C:\tmp\poc\R\1"))]
        );
    }

    #[test]
    fn ledger_skips_invalid_utf8_lines_and_keeps_later_ones() {
        let dir = tempfile::tempdir().unwrap();
        let ledger = Ledger::new(dir.path().join("ledger.jsonl"));
        let a = created("w1:p1", r"C:\t\1");
        let b = created("w2:p1", r"C:\t\2");
        ledger.append(&a).unwrap();
        std::fs::OpenOptions::new()
            .append(true)
            .open(&ledger.path)
            .unwrap()
            .write_all(b"{\"event\":\"\xff\xfe torn\n\r\n")
            .unwrap();
        ledger.append(&b).unwrap();
        assert_eq!(ledger.read_all().unwrap(), vec![a, b]);
    }

    #[test]
    fn canonical_root_matches_the_spelling_of_pane_cwds() {
        let dir = tempfile::tempdir().unwrap();
        let pane_dir = dir.path().join("r").join("1");
        std::fs::create_dir_all(&pane_dir).unwrap();
        // The cwd as herdr reports it: the long, canonical form.
        let cwd = canonical_root(&pane_dir).to_string_lossy().into_owned();
        // The root reached through another spelling (a `..` hop stands in for
        // an 8.3 short name, which a test cannot portably create).
        let odd = dir.path().join("r").join("..");
        let live = vec![pane("w1:p1", Some(&cwd))];
        assert!(panes_under(&live, &odd.to_string_lossy()).is_empty());
        let root = canonical_root(&odd);
        assert!(!root.to_string_lossy().starts_with(r"\\?\"), "{root:?}");
        assert_eq!(panes_under(&live, &root.to_string_lossy()).len(), 1);
        // A root that does not exist comes back as given.
        let missing = dir.path().join("missing");
        assert_eq!(canonical_root(&missing), missing);
    }

    #[cfg(windows)]
    #[test]
    fn panes_under_matches_by_normalised_prefix() {
        let live = vec![
            pane("w1:p1", Some(r"\\?\C:\Tmp\poc\r\1")),
            pane("w2:p1", Some(r"C:\Tmp\poc-other")),
            pane("w3:p1", None),
        ];
        assert_eq!(count_under(&live, "c:/tmp/poc"), 1);
        let got = panes_under(&live, "c:/tmp/poc");
        assert_eq!(got.len(), 1);
        assert_eq!(got[0].pane_id, "w1:p1");
    }

    /// A match here closes a pane, so elsewhere only the exact folder matches.
    #[cfg(not(windows))]
    #[test]
    fn a_sweep_takes_only_panes_in_exactly_the_ledgers_folders() {
        let entries = vec![
            created("w1:p1", "/tmp/poc/r/1"),
            LedgerEntry::Intent {
                run: "r".into(),
                n: 4,
                cwd: "/tmp/poc/r/4".into(),
            },
            created("w3:p1", "/tmp/poc/r/3"),
            LedgerEntry::Closed {
                run: "r".into(),
                pane_id: "w3:p1".into(),
                cwd: "/tmp/poc/r/3".into(),
            },
        ];
        let ours = [
            pane("w1:p1", Some("/tmp/poc/r/1/")),
            pane("w4:p1", Some("/tmp/poc/r/4")),
        ];
        let mut live = ours.to_vec();
        live.extend([
            pane("w1:p1", Some("/tmp/POC/r/1")),
            pane("w2:p1", Some("/TMP/poc/r/4")),
            pane("w1:p1", Some(r"\tmp\poc\r\1")),
            pane("w9:p9", Some("/tmp/poc/r/1")),
            pane("w3:p1", Some("/tmp/poc/r/3")),
            pane("w1:p1", None),
        ]);
        assert_eq!(sweep_targets(&entries, &live), ours);
    }

    #[cfg(not(windows))]
    #[test]
    fn panes_under_matches_the_exact_root_by_whole_parts() {
        let live = vec![
            pane("w1:p1", Some("/tmp/poc/r/1")),
            pane("w2:p1", Some("/tmp/poc-other")),
            pane("w3:p1", Some("/tmp/Poc/r/1")),
            pane("w4:p1", Some("/tmp/poc/../r")),
            pane("w5:p1", None),
        ];
        assert_eq!(panes_under(&live, "/tmp/poc/"), live[..1]);
        assert_eq!(count_under(&live, ""), 0);
    }

    /// A fake process table: pid → image name.
    #[derive(Default)]
    struct FakeProcs(std::collections::HashMap<u32, String>);

    impl ProcessQuery for FakeProcs {
        fn image_of(&self, pid: u32) -> Option<String> {
            self.0.get(&pid).cloned()
        }
    }

    fn procs(pairs: &[(u32, &str)]) -> Arc<dyn ProcessQuery> {
        Arc::new(FakeProcs(
            pairs.iter().map(|(p, i)| (*p, (*i).to_string())).collect(),
        ))
    }

    fn scratch_with(fake: &Arc<FakeRunner>, root: &Path, p: Arc<dyn ProcessQuery>) -> Scratch {
        Scratch::new(
            HerdrClient::new(fake.clone(), OwnedPanes::new()),
            root.to_path_buf(),
            "100-1".into(),
            p,
        )
    }

    fn scratch(fake: &Arc<FakeRunner>, root: &Path) -> Scratch {
        scratch_with(fake, root, procs(&[]))
    }

    fn create_body(cwd: &str) -> String {
        serde_json::json!({"result":{"root_pane":{"workspace_id":"w5","pane_id":"w5:p1","terminal_id":"term_5","cwd":cwd}}}).to_string()
    }

    fn listing(panes: &[(&str, &str)]) -> String {
        let panes: Vec<serde_json::Value> = panes
            .iter()
            .map(|(id, cwd)| serde_json::json!({"workspace_id":"w","pane_id":id,"terminal_id":"t","cwd":cwd}))
            .collect();
        serde_json::json!({"result":{"panes":panes}}).to_string()
    }

    fn created_in(run: &str, pane_id: &str, cwd: &str) -> LedgerEntry {
        LedgerEntry::Created {
            run: run.into(),
            n: 1,
            cwd: cwd.into(),
            workspace_id: "w".into(),
            pane_id: pane_id.into(),
            terminal_id: "t".into(),
        }
    }

    /// A cwd under the scratch root, in the run's spelling.
    fn cwd_in(s: &Scratch, run: &str, n: u32) -> String {
        s.root()
            .join(run)
            .join(n.to_string())
            .to_string_lossy()
            .into_owned()
    }

    #[test]
    fn roots_live_under_the_app_temp_folder() {
        let root = scratch_root();
        assert!(root.ends_with(Path::new("keitora").join("scratch")));
        assert!(root.starts_with(std::env::temp_dir()));
        assert!(!root.to_string_lossy().contains(".keitora"));
    }

    #[test]
    fn run_pid_reads_the_trailing_pid() {
        assert_eq!(run_pid("1700000000-4242"), Some(4242));
        assert_eq!(run_pid(&new_run_id()), Some(std::process::id()));
        assert_eq!(run_pid("nopid"), None);
        assert_eq!(run_pid("1-x"), None);
    }

    #[test]
    fn only_another_live_app_instance_is_protected() {
        let p = procs(&[
            (7, APP_IMAGE),
            (8, "cmd.exe"),
            (9, &APP_IMAGE.to_uppercase()),
        ]);
        assert!(run_is_protected("1-7", "1-1", p.as_ref()));
        assert!(
            run_is_protected("1-9", "1-1", p.as_ref()),
            "case-insensitive"
        );
        assert!(!run_is_protected("1-8", "1-1", p.as_ref()), "a reused pid");
        assert!(!run_is_protected("1-6", "1-1", p.as_ref()), "a dead pid");
        assert!(!run_is_protected("bad", "1-1", p.as_ref()));
        assert!(
            !run_is_protected("1-7", "1-7", p.as_ref()),
            "never our own run"
        );
    }

    #[test]
    fn the_os_query_finds_this_process() {
        let image = OsProcesses.image_of(std::process::id());
        if cfg!(windows) {
            assert!(image.is_some_and(|i| i.to_ascii_lowercase().ends_with(".exe")));
        } else if cfg!(target_os = "macos") {
            let exe = std::env::current_exe().unwrap();
            let name = exe.file_name().unwrap().to_string_lossy().into_owned();
            assert_eq!(image, Some(name));
        } else {
            assert!(image.is_none());
        }
        assert_eq!(OsProcesses.image_of(u32::MAX), None);
    }

    #[test]
    fn create_ledgers_before_and_after_and_guard_closes_on_drop() {
        let dir = tempfile::tempdir().unwrap();
        let fake = Arc::new(FakeRunner::default());
        let s = scratch(&fake, dir.path());
        fake.push_json(&create_body("x"));
        let guard = s.create().unwrap();
        let cwd = guard.pane().cwd.clone();
        assert!(!cwd.starts_with(r"\\?\"), "{cwd}");
        assert!(Path::new(&cwd).is_dir());
        assert!(
            crate::server::herdr::is_under(&cwd, &dir.path().to_string_lossy()) || {
                // The temp dir itself may be reached through a different spelling.
                let canon = std::fs::canonicalize(dir.path()).unwrap();
                crate::server::herdr::is_under(&cwd, strip_verbatim(&canon.to_string_lossy()))
            }
        );
        let calls = fake.calls();
        assert_eq!(calls[0], vec!["workspace", "create", "--cwd", &cwd]);
        let entries = s.ledger().read_all().unwrap();
        assert!(matches!(&entries[0], LedgerEntry::Intent { n: 1, cwd: c, .. } if *c == cwd));
        assert!(matches!(&entries[1], LedgerEntry::Created { pane_id, .. } if pane_id == "w5:p1"));
        fake.push_json(r#"{"error":{"code":"pane_not_found","message":"gone"}}"#);
        drop(guard);
        let calls = fake.calls();
        assert_eq!(calls[1], vec!["pane", "close", "w5:p1"]);
        assert!(matches!(
            s.ledger().read_all().unwrap().last(),
            Some(LedgerEntry::Closed { pane_id, .. }) if pane_id == "w5:p1"
        ));
    }

    #[test]
    fn a_created_pane_is_owned_until_closed() {
        let dir = tempfile::tempdir().unwrap();
        let fake = Arc::new(FakeRunner::default());
        let s = scratch(&fake, dir.path());
        let owned = s.client().owned().clone();
        assert!(owned.is_empty());
        fake.push_json(&create_body("x"));
        let guard = s.create().unwrap();
        assert!(owned.owns_pane("w5:p1") && owned.owns_terminal("term_5"));
        fake.push_json(r#"{"result":{}}"#);
        guard.close().unwrap();
        assert!(!owned.owns_pane("w5:p1") && !owned.owns_terminal("term_5"));
        // A closed pane's id is foreign again: nothing more reaches the runner.
        let before = fake.calls().len();
        assert!(matches!(
            s.client().pane_get("w5:p1"),
            Err(HerdrError::Refused(_))
        ));
        assert_eq!(fake.calls().len(), before);
    }

    #[test]
    fn pane_numbers_only_go_up_even_across_failures() {
        let dir = tempfile::tempdir().unwrap();
        let fake = Arc::new(FakeRunner::default());
        let s = scratch(&fake, dir.path());
        let body = |id: &str| {
            serde_json::json!({"result":{"root_pane":{"workspace_id":"w","pane_id":id,"terminal_id":format!("t-{id}"),"cwd":"x"}}}).to_string()
        };
        fake.push_json(&body("w1:p1"));
        fake.push(Err(HerdrError::Spawn("down".into())));
        fake.push_json(&body("w3:p1"));
        let a = s.create().unwrap();
        assert!(s.create().is_err());
        let b = s.create().unwrap();
        assert_eq!((a.pane().n, b.pane().n), (1, 3));
        assert_ne!(a.pane().cwd, b.pane().cwd);
        let ns: Vec<u32> = s
            .ledger()
            .read_all()
            .unwrap()
            .iter()
            .filter_map(|e| match e {
                LedgerEntry::Intent { n, .. } => Some(*n),
                _ => None,
            })
            .collect();
        assert_eq!(ns, vec![1, 2, 3]);
        // A clone shares the counter.
        fake.push_json(&body("w4:p1"));
        let c = s.clone().create().unwrap();
        assert_eq!(c.pane().n, 4);
        for guard in [a, b, c] {
            fake.push_json(r#"{"result":{}}"#);
            guard.close().unwrap();
        }
    }

    #[test]
    fn explicit_close_disarms_the_guard() {
        let dir = tempfile::tempdir().unwrap();
        let fake = Arc::new(FakeRunner::default());
        let s = scratch(&fake, dir.path());
        fake.push_json(&create_body("x"));
        let guard = s.create().unwrap();
        fake.push_json(r#"{"result":{}}"#);
        guard.close().unwrap();
        // Exactly one close: the drop after an explicit close does nothing.
        let closes = fake
            .calls()
            .iter()
            .filter(|c| c.first().map(String::as_str) == Some("pane"))
            .count();
        assert_eq!(closes, 1);
    }

    #[test]
    fn create_makes_no_status_call_of_its_own() {
        let dir = tempfile::tempdir().unwrap();
        let fake = Arc::new(FakeRunner::default());
        let s = scratch(&fake, dir.path());
        fake.push(Err(HerdrError::Spawn("down".into())));
        assert!(matches!(
            s.create(),
            Err(ScratchError::Herdr(HerdrError::Spawn(_)))
        ));
        let calls = fake.calls();
        assert_eq!(calls.len(), 1);
        assert_eq!(calls[0][..2], ["workspace", "create"]);
        assert!(matches!(
            s.ledger().read_all().unwrap()[..],
            [LedgerEntry::Intent { .. }]
        ));
    }

    #[test]
    fn a_failed_create_leaves_only_the_intent() {
        let dir = tempfile::tempdir().unwrap();
        let fake = Arc::new(FakeRunner::default());
        let s = scratch(&fake, dir.path());
        fake.push(Err(HerdrError::Timeout {
            args: "workspace create".into(),
        }));
        assert!(s.create().is_err());
        let entries = s.ledger().read_all().unwrap();
        assert_eq!(entries.len(), 1);
        assert!(matches!(entries[0], LedgerEntry::Intent { .. }));
        assert!(s.client().owned().is_empty());
    }

    #[test]
    fn sweep_closes_only_matching_panes_and_ledgers_them() {
        let dir = tempfile::tempdir().unwrap();
        let fake = Arc::new(FakeRunner::default());
        let s = scratch(&fake, dir.path());
        let (c1, c2) = (cwd_in(&s, "50-2", 1), cwd_in(&s, "50-2", 2));
        s.ledger()
            .append(&created_in("50-2", "w1:p1", &c1))
            .unwrap();
        s.ledger()
            .append(&created_in("50-2", "w2:p1", &c2))
            .unwrap();
        fake.push_json(&listing(&[
            ("w1:p1", &c1),
            ("w2:p1", r"D:\repos\proj"),
            ("w7:p1", &c2),
        ]));
        fake.push_json(r#"{"result":{}}"#);
        let report = s.sweep().unwrap();
        assert_eq!(report.closed.len(), 1);
        assert_eq!(report.closed[0].pane_id, "w1:p1");
        let calls = fake.calls();
        assert_eq!(calls.len(), 2);
        assert_eq!(calls[1], vec!["pane", "close", "w1:p1"]);
        // The sweep's grant ended with the close.
        assert!(s
            .client()
            .owned()
            .check(&["pane", "close", "w1:p1"])
            .is_err());
        // A second sweep sees it closed in the ledger.
        fake.push_json(&listing(&[("w1:p1", &c1)]));
        assert!(s.sweep().unwrap().closed.is_empty());
    }

    #[test]
    fn sweep_skips_a_live_app_instance_but_not_a_dead_or_foreign_pid() {
        let dir = tempfile::tempdir().unwrap();
        let fake = Arc::new(FakeRunner::default());
        // pid 7 is another live app, pid 8 is some other program (a reused
        // pid), pid 9 is gone.
        let p = procs(&[(7, APP_IMAGE), (8, "cmd.exe")]);
        let s = scratch_with(&fake, dir.path(), p);
        let live_run = cwd_in(&s, "50-7", 1);
        let reused = cwd_in(&s, "50-8", 1);
        let dead = cwd_in(&s, "50-9", 1);
        let live_intent = cwd_in(&s, "50-7", 2);
        s.ledger()
            .append(&created_in("50-7", "w1:p1", &live_run))
            .unwrap();
        s.ledger()
            .append(&created_in("50-8", "w2:p1", &reused))
            .unwrap();
        s.ledger()
            .append(&created_in("50-9", "w3:p1", &dead))
            .unwrap();
        s.ledger()
            .append(&LedgerEntry::Intent {
                run: "50-7".into(),
                n: 2,
                cwd: live_intent.clone(),
            })
            .unwrap();
        fake.push_json(&listing(&[
            ("w1:p1", &live_run),
            ("w2:p1", &reused),
            ("w3:p1", &dead),
            ("w4:p1", &live_intent),
        ]));
        fake.push_json(r#"{"result":{}}"#);
        fake.push_json(r#"{"result":{}}"#);
        let report = s.sweep().unwrap();
        let closed: Vec<&str> = report.closed.iter().map(|p| p.pane_id.as_str()).collect();
        assert_eq!(closed, vec!["w2:p1", "w3:p1"]);
        assert!(fake
            .calls()
            .iter()
            .all(|c| c.get(2).map(String::as_str) != Some("w1:p1")
                && c.get(2).map(String::as_str) != Some("w4:p1")));
    }

    #[test]
    fn sweep_never_touches_a_pane_outside_the_scratch_root() {
        let dir = tempfile::tempdir().unwrap();
        let fake = Arc::new(FakeRunner::default());
        let s = scratch(&fake, dir.path());
        // A ledger line naming a cwd elsewhere (a hand-edited or foreign file).
        s.ledger()
            .append(&created_in("50-9", "w1:p1", r"D:\repos\proj"))
            .unwrap();
        s.ledger()
            .append(&LedgerEntry::Intent {
                run: "50-9".into(),
                n: 2,
                cwd: r"D:\repos\other-proj".into(),
            })
            .unwrap();
        fake.push_json(&listing(&[
            ("w1:p1", r"D:\repos\proj"),
            ("w2:p1", r"D:\repos\other-proj"),
        ]));
        assert!(s.sweep().unwrap().closed.is_empty());
        assert_eq!(fake.calls().len(), 1, "only the listing");
    }

    #[test]
    fn sweep_with_only_an_intent_still_lists_and_closes() {
        let dir = tempfile::tempdir().unwrap();
        let fake = Arc::new(FakeRunner::default());
        let s = scratch(&fake, dir.path());
        fake.push(Err(HerdrError::Timeout {
            args: "workspace create".into(),
        }));
        assert!(s.create().is_err());
        let cwd = match &s.ledger().read_all().unwrap()[0] {
            LedgerEntry::Intent { cwd, .. } => cwd.clone(),
            other => panic!("{other:?}"),
        };
        // herdr made the pane after all.
        let listed = listing(&[("w5:p1", &cwd)]);
        fake.push_json(&listed);
        fake.push_json(r#"{"result":{}}"#);
        let report = s.sweep().unwrap();
        assert_eq!(report.closed.len(), 1);
        assert_eq!(
            fake.calls().last().unwrap(),
            &vec!["pane", "close", "w5:p1"]
        );
        // The Closed record settles the intent: a second sweep leaves it be.
        fake.push_json(&listed);
        assert!(s.sweep().unwrap().closed.is_empty());
    }

    #[test]
    fn sweep_with_an_empty_ledger_lists_nothing() {
        let dir = tempfile::tempdir().unwrap();
        let fake = Arc::new(FakeRunner::default());
        let s = scratch(&fake, dir.path());
        assert_eq!(s.sweep().unwrap(), SweepReport::default());
        assert!(fake.calls().is_empty());
    }

    #[test]
    fn a_failed_sweep_close_keeps_an_own_pane_owned() {
        let dir = tempfile::tempdir().unwrap();
        let fake = Arc::new(FakeRunner::default());
        let s = scratch(&fake, dir.path());
        fake.push_json(&create_body("x"));
        let guard = s.create().unwrap();
        let cwd = guard.pane().cwd.clone();
        fake.push_json(&listing(&[("w5:p1", &cwd)]));
        fake.push(Err(HerdrError::Timeout {
            args: "pane close".into(),
        }));
        let report = s.sweep().unwrap();
        assert_eq!(report.failed.len(), 1);
        assert!(
            s.client().owned().owns_pane("w5:p1"),
            "the guard can still close it"
        );
        fake.push_json(r#"{"result":{}}"#);
        guard.close().unwrap();
    }
}
