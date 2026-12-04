//! The live Surfaces: every one but Diff is implemented on the one [`Exec`] itself (one
//! file per Surface); [`LiveDiff`] is a struct over it that also holds the diff engine and
//! its pools, and reaches the executor's plumbing through `Deref`.

use std::sync::Arc;

use futures::future::FutureExt;
use keitora_core::diff::Engine;
use keitora_surfaces::BackendFuture;

use super::{failed, Exec};

mod agent_updates;
mod diff;
mod perf;
mod projects;
mod sessions;
mod settings;
mod tasks;

/// The live Diff Surface: the diff engine, its blocking pools and its watch thread (the
/// summary scans have their own pool, so a slow scan never holds up a file's diff or a
/// revision tick).
pub struct LiveDiff {
    exec: Arc<Exec>,
    engine: Engine,
    pool: crate::diff::Pool,
    scans: crate::diff::Pool,
    watching: crate::diff::Watching,
}

impl LiveDiff {
    pub(crate) fn new(exec: &Arc<Exec>) -> LiveDiff {
        let engine = Engine::default();
        LiveDiff {
            exec: Arc::clone(exec),
            pool: crate::diff::Pool::new(crate::diff::POOL_THREADS),
            scans: crate::diff::Pool::new(crate::diff::SCAN_THREADS),
            watching: crate::diff::Watching::new(engine.clone()),
            engine,
        }
    }

    /// How many holders the diff watcher of `worktree` in project `key` has.
    #[cfg(test)]
    pub(crate) fn watchers(&self, key: &str, worktree: &str) -> usize {
        self.state
            .diff_target(key, worktree)
            .map(|t| self.engine.watchers.holders(&t.dir))
            .unwrap_or(0)
    }

    /// Resolve a diff target on the worker, then run `f` on it on `pool` (the summary
    /// scans have their own, so a slow scan never holds up a file's diff).
    fn diff_call<T: Send + 'static>(
        &self,
        pool: &crate::diff::Pool,
        key: &str,
        worktree: &str,
        f: impl FnOnce(&Engine, &crate::diff::Target) -> Result<T, String> + Send + 'static,
    ) -> BackendFuture<T> {
        let (key, worktree) = (key.to_string(), worktree.to_string());
        let resolve = self.job(move |s| s.diff_target(&key, &worktree));
        let (pool, engine) = (pool.clone(), self.engine.clone());
        async move {
            let t = resolve.await?;
            pool.run(move || f(&engine, &t).map_err(failed)).await
        }
        .boxed()
    }
}

impl std::ops::Deref for LiveDiff {
    type Target = Exec;
    fn deref(&self) -> &Exec {
        &self.exec
    }
}
