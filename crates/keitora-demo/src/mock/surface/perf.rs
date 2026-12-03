//! The Demo's Perf Surface.

use std::sync::Arc;

use keitora_surfaces::perf::PerfSnapshot;
use keitora_surfaces::{BackendFuture, Perf, PerfLease};

use crate::mock::{Action, Demo, LoggedAction};

impl Perf for Demo {
    /// Logged, and counted at once; the lease's drop logs its release.
    fn perf_watch(&self) -> PerfLease {
        self.inner.mutate(|st| {
            st.log.push(LoggedAction {
                action: Action::PerfWatch,
                failed: false,
                delay: None,
            });
            st.perf_watch();
        });
        let weak = Arc::downgrade(&self.inner);
        PerfLease::new(move || {
            if let Some(inner) = weak.upgrade() {
                inner.mutate(|st| {
                    st.log.push(LoggedAction {
                        action: Action::PerfRelease,
                        failed: false,
                        delay: None,
                    });
                    st.perf_release();
                });
            }
        })
    }

    fn perf_snapshot(&self) -> BackendFuture<Option<PerfSnapshot>> {
        self.read(|st| st.perf.latest.clone())
    }
}
