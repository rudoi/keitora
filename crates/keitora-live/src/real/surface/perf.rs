//! The live Perf Surface.

use std::sync::atomic::Ordering;
use std::sync::Arc;

use futures::future::{self, FutureExt};
use keitora_surfaces::perf::PerfSnapshot;
use keitora_surfaces::{BackendFuture, PerfLease};

use crate::real::{map_one, start_perf, Exec};
impl keitora_surfaces::Perf for Exec {
    /// Keep the sampler running (with no herdr panes: machine, Keitora, the worktrees by
    /// path, and Other) while the lease lives: the poll renews the sampler's lease on each
    /// tick while any lease is held, and the last drop releases it at once.
    fn perf_watch(&self) -> PerfLease {
        self.state.perf_holders.fetch_add(1, Ordering::SeqCst);
        // The lease renews now, not when the worker reaches the start: a start queued
        // behind slow work would otherwise find the sampler's lease lapsed.
        self.state.perf.lease.renew(std::time::Instant::now());
        let me = Arc::downgrade(&self.state);
        self.worker.queue(Box::new(move || {
            if let Some(s) = me.upgrade() {
                start_perf(&s);
            }
        }));
        let holders = Arc::clone(&self.state.perf_holders);
        let perf = Arc::clone(&self.state.perf);
        let queue = self.worker.sender();
        PerfLease::new(move || {
            if holders.fetch_sub(1, Ordering::SeqCst) != 1 {
                return;
            }
            // Now, and again on the worker after any start still queued there.
            perf.unsubscribe();
            let _ = queue.send(Box::new(move || {
                if holders.load(Ordering::SeqCst) == 0 {
                    perf.unsubscribe();
                }
            }));
        })
    }

    fn perf_snapshot(&self) -> BackendFuture<Option<PerfSnapshot>> {
        let snap = self.state.perf.snapshot();
        future::ready(Ok(snap.and_then(|s| map_one(&s)))).boxed()
    }
}
