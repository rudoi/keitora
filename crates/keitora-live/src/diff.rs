//! The real backend's diff surface over the core diff engine (`keitora_core::diff`).
//!
//! - A diff call resolves its target on the backend's worker (registry key → project →
//!   worktree folder, `NotFound` when any is unknown or the folder is missing), then runs the
//!   git work on a small [`Pool`], so a slow scan never holds up the worker's registry calls.
//! - Watching runs on its own thread ([`Watching`]): a guard's acquire and release both pass
//!   through the worker first, so a release can never overtake its acquire, and the release
//!   uses the folder the acquire resolved.
//! - Core values become the model's by field copies ([`summary_row`], [`file_diff`], …), never
//!   through JSON: a file diff can be tens of thousands of lines.

use std::panic::{catch_unwind, AssertUnwindSafe};
use std::path::{Path, PathBuf};
use std::sync::{mpsc, Arc, Mutex};

use futures::channel::oneshot;
use futures::future::{self, FutureExt};
use keitora_core::diff::{self as engine, highlight, parse, Engine};
use keitora_core::locks::lock;
use keitora_surfaces::diff as model;
use keitora_surfaces::{BackendError, BackendFuture};
use keitora_tasks::{ProjectConfig, UserConfig};

use crate::real::stopped;
use crate::registry_view::RegistryView;

/// How many threads run diff work (file diffs, revisions, bases).
pub const POOL_THREADS: usize = 4;
/// How many threads run the summary scans, apart from the rest.
pub const SCAN_THREADS: usize = 2;

/// A worktree a diff call is about: its project's config and its folder.
pub struct Target {
    pub config: ProjectConfig,
    pub dir: PathBuf,
    /// The home's view of the registry it was read through and the project's key there, to
    /// read its base afresh through the same view.
    view: RegistryView,
    key: String,
}

/// Resolve `worktree` of project `key` in `user` (read through `view`): the project must be
/// registered, the worktree configured or the main one, and its folder present.
pub(crate) fn target(
    user: &UserConfig,
    view: &RegistryView,
    key: &str,
    worktree: &str,
) -> Result<Target, BackendError> {
    let pref = user
        .projects
        .get(key)
        .ok_or_else(|| BackendError::NotFound(format!("project {key}")))?;
    let config = view
        .resolve(pref)
        .map_err(|e| BackendError::Failed(e.to_string()))?;
    // A configured worktree (or the main one) by a plain folder name only.
    let dir = keitora_core::projects::open::configured_worktree_path(&config, worktree)
        .map_err(|_| BackendError::NotFound(format!("worktree {worktree}")))?;
    if !dir.is_dir() {
        return Err(BackendError::NotFound(format!(
            "worktree {worktree} has no folder"
        )));
    }
    Ok(Target {
        config,
        dir,
        view: view.clone(),
        key: key.to_string(),
    })
}

type Job = Box<dyn FnOnce() + Send>;

/// A fixed set of threads for blocking diff work. Cloning shares it; its threads end once
/// every clone is dropped and the queue is drained.
#[derive(Clone)]
pub struct Pool {
    tx: mpsc::Sender<Job>,
}

impl Pool {
    pub fn new(threads: usize) -> Pool {
        let (tx, rx) = mpsc::channel::<Job>();
        let rx = Arc::new(Mutex::new(rx));
        for i in 0..threads.max(1) {
            let rx = Arc::clone(&rx);
            std::thread::Builder::new()
                .name(format!("keitora-diff-{i}"))
                .spawn(move || loop {
                    let job = match lock(&rx).recv() {
                        Ok(job) => job,
                        Err(_) => break,
                    };
                    job();
                })
                .expect("spawning a diff thread");
        }
        Pool { tx }
    }

    /// Run `f` on a pool thread. A panic answers `Failed`; a stopped pool `Unavailable`.
    pub fn run<T: Send + 'static>(
        &self,
        f: impl FnOnce() -> Result<T, BackendError> + Send + 'static,
    ) -> BackendFuture<T> {
        let (tx, rx) = oneshot::channel();
        let job: Job = Box::new(move || {
            let r = catch_unwind(AssertUnwindSafe(f))
                .unwrap_or_else(|_| Err(BackendError::Failed("a diff thread hit a bug".into())));
            let _ = tx.send(r);
        });
        if self.tx.send(job).is_err() {
            return future::ready(Err(stopped())).boxed();
        }
        rx.map(|r| r.unwrap_or_else(|_| Err(stopped()))).boxed()
    }
}

/// The folder a watch guard's acquire resolved (`None` until then, or if it failed).
pub type WatchSlot = Arc<Mutex<Option<PathBuf>>>;

enum WatchOp {
    Acquire(PathBuf),
    Release(WatchSlot),
}

/// The thread that starts and stops watchers, in the order the worker hands it work.
#[derive(Clone)]
pub struct Watching {
    tx: mpsc::Sender<WatchOp>,
}

impl Watching {
    pub fn new(engine: Engine) -> Watching {
        let (tx, rx) = mpsc::channel::<WatchOp>();
        std::thread::Builder::new()
            .name("keitora-diff-watch".into())
            .spawn(move || {
                for op in rx {
                    // A panicking op is dropped, not the thread: watching goes on for the rest.
                    let run = AssertUnwindSafe(|| match op {
                        WatchOp::Acquire(dir) => engine.watchers.acquire(&dir),
                        WatchOp::Release(slot) => {
                            if let Some(dir) = lock(&slot).take() {
                                engine.watchers.release(&dir);
                            }
                        }
                    });
                    if catch_unwind(run).is_err() {
                        eprintln!("keitora-app: a diff watch operation panicked");
                    }
                }
            })
            .expect("spawning the diff watch thread");
        Watching { tx }
    }

    /// Start watching `dir`, and record it in `slot` for the release.
    pub fn acquire(&self, dir: PathBuf, slot: &WatchSlot) {
        *lock(slot) = Some(dir.clone());
        let _ = self.tx.send(WatchOp::Acquire(dir));
    }

    /// Stop the watch `slot` holds (nothing if its acquire never resolved).
    pub fn release(&self, slot: WatchSlot) {
        let _ = self.tx.send(WatchOp::Release(slot));
    }
}

/// The base source for `t`, read when the engine's base cache misses: the project's config as
/// the home's view of the registry has it then (a base set since `t` was resolved must not be
/// cached as the old one), else the config `t` was resolved with. An entry since moved out of
/// the view (outside the home, or not the live lane's project) is never followed.
pub fn spec(t: &Target) -> keitora_tasks::DiffBase {
    let now = t.view.project_config(&t.key);
    engine::base_spec_in(now.as_ref().unwrap_or(&t.config), &t.dir)
}

// ── Core → model ─────────────────────────────────────────────────────────────

fn status(s: parse::DiffStatus) -> model::DiffStatus {
    match s {
        parse::DiffStatus::Added => model::DiffStatus::Added,
        parse::DiffStatus::Modified => model::DiffStatus::Modified,
        parse::DiffStatus::Deleted => model::DiffStatus::Deleted,
        parse::DiffStatus::Renamed => model::DiffStatus::Renamed,
        parse::DiffStatus::Untracked => model::DiffStatus::Untracked,
    }
}

pub fn summary_row(r: parse::DiffFileSummary) -> model::DiffFileSummary {
    model::DiffFileSummary {
        path: r.path,
        old_path: r.old_path,
        status: status(r.status),
        added: r.added,
        deleted: r.deleted,
        binary: r.binary,
    }
}

pub fn summary_rows(rows: Vec<parse::DiffFileSummary>) -> Vec<model::DiffFileSummary> {
    rows.into_iter().map(summary_row).collect()
}

fn span(s: highlight::Span) -> model::Span {
    model::Span {
        len: s.len,
        cls: s.cls,
    }
}

fn line(l: parse::DiffLine) -> model::DiffLine {
    model::DiffLine {
        kind: match l.kind {
            parse::DiffLineKind::Context => model::DiffLineKind::Context,
            parse::DiffLineKind::Add => model::DiffLineKind::Add,
            parse::DiffLineKind::Del => model::DiffLineKind::Del,
        },
        old_no: l.old_no,
        new_no: l.new_no,
        text: l.text,
        spans: l.spans.map(|s| s.into_iter().map(span).collect()),
    }
}

pub fn file_diff(d: parse::FileDiff) -> model::FileDiff {
    model::FileDiff {
        binary: d.binary,
        truncated: d.truncated,
        hunks: d
            .hunks
            .into_iter()
            .map(|h| model::DiffHunk {
                old_start: h.old_start,
                old_lines: h.old_lines,
                new_start: h.new_start,
                new_lines: h.new_lines,
                header: h.header,
                lines: h.lines.into_iter().map(line).collect(),
            })
            .collect(),
    }
}

pub fn base_info(b: engine::DiffBaseInfo) -> model::DiffBaseInfo {
    model::DiffBaseInfo {
        ref_name: b.ref_name,
        compare: match b.compare {
            engine::Compare::MergeBase => model::Compare::MergeBase,
            engine::Compare::Tip => model::Compare::Tip,
        },
        error: b.error,
    }
}

/// A model base as the config's.
pub fn base_spec(b: model::DiffBase) -> keitora_tasks::DiffBase {
    match b {
        model::DiffBase::Auto => keitora_tasks::DiffBase::Auto,
        model::DiffBase::Ref { name } => keitora_tasks::DiffBase::Ref { name },
        model::DiffBase::Upstream => keitora_tasks::DiffBase::Upstream,
        model::DiffBase::ForkPoint { parent } => keitora_tasks::DiffBase::ForkPoint { parent },
    }
}

/// Set (or clear) `worktree`'s base override in the registry at `registry`, for the project
/// `t` resolved. The worktree was validated by [`target`], so the write never adds an entry.
pub fn write_base(
    registry: &Path,
    t: &Target,
    worktree: &str,
    base: Option<model::DiffBase>,
) -> Result<(), BackendError> {
    let base = base.map(base_spec);
    let entries = t.config.worktree_entries();
    // Through the home's own registry file only; a root that matches no project changes
    // nothing and saves nothing.
    #[allow(clippy::disallowed_methods)] // the registry from State::registry_for_write
    let saved = UserConfig::update_at(registry, |user| {
        user.set_worktree_diff_base_by_root(&t.config.root, worktree, base, &entries)
            .then_some(())
    })
    .map_err(|e| BackendError::Failed(e.to_string()))?;
    if saved.is_none() {
        return Err(BackendError::NotFound(format!(
            "no registry entry for {}",
            t.config.root.display()
        )));
    }
    engine::invalidate_base(&t.dir);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    #[test]
    fn a_blocked_pool_thread_leaves_the_others_working() {
        let pool = Pool::new(2);
        let (hold_tx, hold_rx) = std::sync::mpsc::channel::<()>();
        let blocked = pool.run(move || {
            let _ = hold_rx.recv();
            Ok(1)
        });
        let quick = pool.run(|| Ok(2));
        assert_eq!(futures::executor::block_on(quick).unwrap(), 2);
        hold_tx.send(()).unwrap();
        assert_eq!(futures::executor::block_on(blocked).unwrap(), 1);
    }

    #[test]
    fn a_panicking_job_answers_failed_and_the_pool_survives() {
        let pool = Pool::new(1);
        let r: Result<(), _> = futures::executor::block_on(pool.run(|| panic!("boom")));
        assert!(matches!(r, Err(BackendError::Failed(_))));
        assert_eq!(futures::executor::block_on(pool.run(|| Ok(3))).unwrap(), 3);
    }

    #[test]
    fn a_release_uses_the_acquired_folder_and_nothing_without_one() {
        let engine = Engine::default();
        let watching = Watching::new(engine.clone());
        let dir = std::env::temp_dir().join("keitora-real-watch-test");
        let slot: WatchSlot = Arc::default();
        watching.acquire(dir.clone(), &slot);
        // A release whose acquire never resolved does nothing.
        watching.release(Arc::default());
        let wait = |n: usize| {
            for _ in 0..200 {
                if engine.watchers.holders(&dir) == n {
                    return true;
                }
                std::thread::sleep(Duration::from_millis(5));
            }
            false
        };
        assert!(wait(1));
        watching.release(slot);
        assert!(wait(0));
    }

    #[test]
    fn core_values_copy_into_the_models_field_for_field() {
        let row = summary_row(parse::DiffFileSummary {
            path: "b.rs".into(),
            old_path: Some("a.rs".into()),
            status: parse::DiffStatus::Renamed,
            added: 2,
            deleted: 1,
            binary: false,
        });
        assert_eq!(row.status, model::DiffStatus::Renamed);
        assert_eq!(row.old_path.as_deref(), Some("a.rs"));
        let d = file_diff(parse::parse_unified_diff(
            "@@ -1,2 +1,2 @@\n ctx\n-old\n+new\n",
        ));
        let kinds: Vec<_> = d.hunks[0].lines.iter().map(|l| l.kind).collect();
        assert_eq!(
            kinds,
            [
                model::DiffLineKind::Context,
                model::DiffLineKind::Del,
                model::DiffLineKind::Add
            ]
        );
        assert_eq!(d.hunks[0].lines[1].old_no, Some(2));
        let b = base_info(engine::DiffBaseInfo {
            ref_name: "main".into(),
            compare: engine::Compare::Tip,
            error: None,
        });
        assert_eq!(b.compare, model::Compare::Tip);
        assert_eq!(
            base_spec(model::DiffBase::ForkPoint {
                parent: "develop".into()
            }),
            keitora_tasks::DiffBase::ForkPoint {
                parent: "develop".into()
            }
        );
    }
}
