//! The Perf Surface: the per-worktree CPU, memory and disk sampler.

use crate::perf::{PerfLease, PerfSnapshot};
use crate::BackendFuture;

pub trait Perf: Send + Sync {
    /// Sample while the returned lease lives; the last lease's drop stops sampling at once
    /// and clears the snapshot.
    fn perf_watch(&self) -> PerfLease;
    /// The latest sample; `None` while not sampling or before the first.
    fn perf_snapshot(&self) -> BackendFuture<Option<PerfSnapshot>>;
}
