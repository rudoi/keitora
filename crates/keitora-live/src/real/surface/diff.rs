//! The live Diff Surface.

use std::sync::Arc;

use keitora_surfaces::{BackendFuture, DiffWatch, Event};

use super::LiveDiff;
impl keitora_surfaces::Diff for LiveDiff {
    fn diff_summary(
        &self,
        key: &str,
        worktree: &str,
        ignore_ws: bool,
    ) -> BackendFuture<Vec<keitora_surfaces::diff::DiffFileSummary>> {
        self.diff_call(&self.scans, key, worktree, move |engine, t| {
            engine
                .summary(&t.dir, &|| crate::diff::spec(t), ignore_ws)
                .map(crate::diff::summary_rows)
        })
    }

    fn diff_committed(
        &self,
        key: &str,
        worktree: &str,
        ignore_ws: bool,
    ) -> BackendFuture<Vec<keitora_surfaces::diff::DiffFileSummary>> {
        self.diff_call(&self.scans, key, worktree, move |engine, t| {
            engine
                .committed(&t.dir, &|| crate::diff::spec(t), ignore_ws)
                .map(crate::diff::summary_rows)
        })
    }

    fn file_diff(
        &self,
        key: &str,
        worktree: &str,
        query: &keitora_surfaces::diff::FileDiffQuery,
    ) -> BackendFuture<Arc<keitora_surfaces::diff::FileDiff>> {
        let q = query.clone();
        self.diff_call(&self.pool, key, worktree, move |engine, t| {
            engine
                .file_diff(
                    &t.dir,
                    &|| crate::diff::spec(t),
                    &q.path,
                    q.old_path.as_deref(),
                    q.ignore_ws,
                    q.untracked,
                )
                .map(|d| Arc::new(crate::diff::file_diff(d)))
        })
    }

    fn diff_revision(&self, key: &str, worktree: &str) -> BackendFuture<String> {
        self.diff_call(&self.pool, key, worktree, |engine, t| {
            Ok(engine.revision(&t.dir, &|| crate::diff::spec(t)))
        })
    }

    fn diff_base(
        &self,
        key: &str,
        worktree: &str,
    ) -> BackendFuture<keitora_surfaces::diff::DiffBaseInfo> {
        self.diff_call(&self.pool, key, worktree, |engine, t| {
            Ok(crate::diff::base_info(
                engine.base_info(&t.dir, &|| crate::diff::spec(t)),
            ))
        })
    }

    /// Validated first (an unknown worktree would otherwise be added to the registry), then
    /// written through the home's own registry; one `DiffBaseChanged` follows.
    fn set_diff_base(
        &self,
        key: &str,
        worktree: &str,
        base: Option<keitora_surfaces::diff::DiffBase>,
    ) -> BackendFuture<()> {
        let (key, worktree) = (key.to_string(), worktree.to_string());
        let poller = Arc::clone(&self.poller);
        self.job(move |s| {
            let registry = s.registry_for_write()?;
            let t = s.diff_target(&key, &worktree)?;
            // The app's own write, which tells its own event: never a `ProjectsChanged`.
            poller.own_write(s, || crate::diff::write_base(registry, &t, &worktree, base))?;
            s.send(Event::DiffBaseChanged { key });
            Ok(())
        })
    }

    /// The acquire resolves the folder on the worker and hands it to the watch thread; the
    /// guard's release goes the same way, so it never overtakes the acquire.
    fn diff_watch(&self, key: &str, worktree: &str) -> DiffWatch {
        let slot: crate::diff::WatchSlot = Arc::default();
        let (key, worktree) = (key.to_string(), worktree.to_string());
        let (watching, acquired) = (self.watching.clone(), Arc::clone(&slot));
        // The job is queued when it is made; nobody waits for its answer.
        drop(self.job(move |s| {
            let t = s.diff_target(&key, &worktree)?;
            watching.acquire(t.dir, &acquired);
            Ok(())
        }));
        let (tx, watching) = (self.worker.tx.clone(), self.watching.clone());
        DiffWatch::new(move || {
            let _ = tx.send(Box::new(move || watching.release(slot)));
        })
    }
}
